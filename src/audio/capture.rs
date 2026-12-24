//! Records what the computer plays (the default output's monitor) with PipeWire's
//! `pw-record`, and turns it into bar heights on a reader thread. No audio library:
//! `pw-record` ships with PipeWire and writes raw samples to a pipe.
//!
//! The stream is *passive*: it doesn't keep the output running. When nothing plays,
//! PipeWire suspends the output and no samples arrive, so the thread sleeps.

use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::Duration;

use super::meter::Meter;
use super::spectrum::Spectrum;

pub const SAMPLE_RATE: u32 = 48_000;
/// ~43 ms above the bass, twice that for the bass: a sound shows within ~2 frames.
const FFT_SIZE: usize = 2048;
/// Most bytes read at a time.
const READ_BYTES: usize = 16 * 1024;

pub struct Capture {
    child: Child,
}

impl Capture {
    /// Starts recording; bar heights (`bands` of them, 0..1) arrive on the channel,
    /// `fps` times a second while a bar moves. When the sound stops, the bars fall to
    /// zero and nothing more is sent.
    pub fn start(bands: usize, fps: u32) -> io::Result<(Self, async_channel::Receiver<Vec<f32>>)> {
        let mut command = Command::new("pw-record");
        // GPUI quits without dropping its entities, so `Drop` doesn't run at exit; and
        // while nothing plays the recorder never writes, so it wouldn't notice the
        // closed pipe either. Have the kernel stop it when Fenstr dies.
        // SAFETY: prctl is async-signal-safe; nothing else runs between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command
            .args([
                "-P",
                "{ stream.capture.sink=true node.passive=true node.name=fenstr-visualizer \
                 node.description=\"Fenstr visualizer\" application.name=Fenstr }",
                "--latency",
                "20ms",
                "--rate",
                &SAMPLE_RATE.to_string(),
                "--channels",
                "1",
                "--format",
                "f32",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdout = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let (tx, rx) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("audio-capture".into())
            .spawn(move || analyze_stream(Pipe(stdout), bands, fps, &tx))?;
        Ok((Self { child }, rx))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What the analysis reads from.
trait Source {
    /// Waits for data, at most `timeout` (`None`: as long as it takes). `false` if
    /// none came in time.
    fn wait(&mut self, timeout: Option<Duration>) -> bool;
    /// Like [`Read::read`]: 0 means the stream ended.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
}

struct Pipe(ChildStdout);

impl Source for Pipe {
    fn wait(&mut self, timeout: Option<Duration>) -> bool {
        let mut fd = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = timeout.map_or(-1, |t| t.as_millis().min(60_000) as i32);
        // SAFETY: one valid pollfd, for the duration of the call.
        let ready = unsafe { libc::poll(&raw mut fd, 1, ms) };
        // An error (EINTR) or a hang-up: let `read` find out.
        ready != 0
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

/// Runs until the stream ends (recorder stopped) or nobody listens.
///
/// When nothing plays, PipeWire stops sending at once (no trailing silence): if no data
/// comes for a frame while bars are up, they fall as if it were silent.
fn analyze_stream(
    mut input: impl Source,
    bands: usize,
    fps: u32,
    tx: &async_channel::Sender<Vec<f32>>,
) {
    let mut spectrum = Spectrum::new(SAMPLE_RATE, FFT_SIZE, bands);
    let hop = (SAMPLE_RATE / fps.max(1)) as usize;
    let dt = hop as f32 / SAMPLE_RATE as f32;
    let frame_time = Duration::from_secs_f32(dt);
    let window = spectrum.window_len();
    let mut history: Vec<f32> = Vec::with_capacity(window + READ_BYTES / 4);
    let mut since_frame = 0;
    let mut bytes = [0u8; READ_BYTES];
    // A sample split across two reads.
    let mut partial: Vec<u8> = Vec::with_capacity(4);
    let mut frame = Vec::with_capacity(bands);
    let silence = vec![0.0; bands];
    let mut meter = Meter::new(bands);
    loop {
        let active = meter.is_active();
        let changed = if input.wait(active.then_some(frame_time)) {
            let n = match input.read(&mut bytes) {
                Ok(0) | Err(_) => {
                    tracing::debug!("audio capture ended");
                    return;
                }
                Ok(n) => n,
            };
            partial.extend_from_slice(&bytes[..n]);
            let whole = partial.len() / 4 * 4;
            history.extend(
                partial[..whole]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes(*b)),
            );
            since_frame += whole / 4;
            partial.drain(..whole);
            let excess = history.len().saturating_sub(window);
            history.drain(..excess);
            if since_frame < hop {
                continue;
            }
            since_frame = 0;
            spectrum.analyze(&history, &mut frame);
            meter.update(&frame, dt)
        } else {
            // The sound stopped; start from silence when it comes back.
            history.clear();
            since_frame = 0;
            meter.update(&silence, dt)
        };
        // Capacity 1: a frame the UI hasn't taken yet is replaced by the newer one.
        if changed && tx.force_send(meter.levels().to_vec()).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(samples: impl Iterator<Item = f32>) -> Vec<u8> {
        samples.flat_map(f32::to_le_bytes).collect()
    }

    /// Hands out `piece` bytes per read; once out of data, waits time out until
    /// `timeouts` of them have passed, then the stream ends.
    struct Fake {
        data: Vec<u8>,
        at: usize,
        piece: usize,
        timeouts: usize,
    }

    impl Source for Fake {
        fn wait(&mut self, timeout: Option<Duration>) -> bool {
            if self.at < self.data.len() {
                return true;
            }
            if timeout.is_some() && self.timeouts > 0 {
                self.timeouts -= 1;
                return false;
            }
            true // `read` then reports the end
        }

        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.piece.min(buf.len()).min(self.data.len() - self.at);
            buf[..n].copy_from_slice(&self.data[self.at..self.at + n]);
            self.at += n;
            Ok(n)
        }
    }

    fn run(data: Vec<u8>, piece: usize, timeouts: usize) -> Vec<Vec<f32>> {
        let (tx, rx) = async_channel::unbounded();
        let fake = Fake {
            data,
            at: 0,
            piece,
            timeouts,
        };
        analyze_stream(fake, 16, 10, &tx);
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    fn tone(seconds: f32) -> Vec<u8> {
        let rate = SAMPLE_RATE as f32;
        let n = (rate * seconds) as usize;
        pcm((0..n).map(|i| 0.3 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate).sin()))
    }

    fn settles(frames: &[Vec<f32>]) -> bool {
        let zero = |f: &Vec<f32>| f.iter().all(|&l| l == 0.0);
        frames.iter().filter(|f| zero(f)).count() == 1 && frames.last().is_some_and(zero)
    }

    #[test]
    fn bars_fall_when_the_stream_stops_mid_sound() {
        // PipeWire stops sending as soon as nothing plays; pieces that split samples.
        let frames = run(tone(1.0), 3838, 50);
        assert!(frames.iter().any(|f| f.iter().any(|&l| l > 0.5)));
        assert!(settles(&frames), "{:?}", frames.last());
    }

    #[test]
    fn frames_follow_the_sound_then_settle() {
        let rate = SAMPLE_RATE as f32;
        let second = SAMPLE_RATE as usize;
        let tone =
            (0..second).map(|i| 0.3 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate).sin());
        let mut stream = pcm(std::iter::repeat_n(0.0, second));
        stream.extend(pcm(tone));
        stream.extend(pcm(std::iter::repeat_n(0.0, second)));

        let frames = run(stream, 4096, 0);
        let lit = frames.iter().filter(|f| f.iter().any(|&l| l > 0.5)).count();
        let zero = frames
            .iter()
            .filter(|f| f.iter().all(|&l| l == 0.0))
            .count();
        // The leading silence sends nothing; the tone raises the bars, which then hold
        // still (nothing sent while they don't move), fall, and send exactly one zero
        // frame. The tone lasts 10 frames: fewer were sent.
        assert!(lit >= 3, "{lit} lit of {}", frames.len());
        assert!(frames.len() - zero < 16, "{}", frames.len());
        assert_eq!(zero, 1);
        assert!(frames.last().unwrap().iter().all(|&l| l == 0.0));
    }
}
