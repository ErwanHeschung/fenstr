//! Trims the graphics drivers loaded into Fenstr's own process (never into the programs
//! run in its terminals: see [`hidden_from_children`]).
//!
//! - **Sleeping GPUs stay asleep.** GPUI enumerates every Vulkan device before it picks
//!   the one the compositor uses. On a laptop with a discrete GPU in runtime suspend
//!   (Intel + NVIDIA, say), that wakes it: about 1.5 s before the first frame
//!   (measured: 2 s → 0.24 s without it), and power. GPUI would not render on it anyway:
//!   a GPU the compositor used would not be asleep. Their Vulkan drivers are left out
//!   (`VK_LOADER_DRIVERS_DISABLE`).
//! - **Drivers of absent hardware** (Apple, AMD, virtual GPUs on an Intel laptop…) are
//!   left out too: the loader would load every installed Mesa driver (measured: 143 →
//!   135 MB resident). Only drivers known to need a kernel driver are concerned; the
//!   software renderer (llvmpipe) stays as a fallback, and nothing is left out if no GPU
//!   can be listed.
//! - **No OpenGL when Vulkan is sure to work.** GPUI asks wgpu for Vulkan *and* GL and
//!   initializes both, though it renders with Vulkan: EGL and the GL driver cost 30 ms
//!   of startup and 11 MB. When every awake GPU is Intel (i915/xe), AMD (amdgpu) or
//!   NVIDIA's own driver and its Vulkan driver is installed, EGL gets no vendor library
//!   (`__EGL_VENDOR_LIBRARY_FILENAMES`), so wgpu skips GL at once. nouveau is not in
//!   the list: NVK doesn't drive cards older than Turing, GL may be needed there.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const VK_VAR: &str = "VK_LOADER_DRIVERS_DISABLE";
const EGL_VAR: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";
/// Either of these set by the user: EGL is left alone.
const EGL_USER_VARS: [&str; 2] = [EGL_VAR, "__EGL_VENDOR_LIBRARY_DIRS"];

/// The variables Fenstr set (terminals must not inherit them).
static SET_BY_US: OnceLock<Vec<&'static str>> = OnceLock::new();

/// Call first thing in `main`, before any thread starts (it changes the environment).
pub fn trim_gpu_drivers() {
    let mut set = Vec::new();
    if std::env::var_os(VK_VAR).is_none() {
        let mut globs = sleeping_secondary_drivers(Path::new("/sys/bus/pci/devices"));
        for glob in absent_hardware_drivers(Path::new("/sys/class/drm")) {
            if !globs.contains(&glob) {
                globs.push(glob);
            }
        }
        if !globs.is_empty() {
            tracing::debug!(?globs, "leaving sleeping or absent GPUs out of Vulkan");
            // SAFETY: called at the start of `main`, before any other thread exists.
            unsafe { std::env::set_var(VK_VAR, globs.join(",")) };
            set.push(VK_VAR);
        }
    }
    if EGL_USER_VARS.iter().all(|v| std::env::var_os(v).is_none())
        && vulkan_is_sure(Path::new("/sys/class/drm"), &vulkan_manifest_dirs())
    {
        tracing::debug!("Vulkan drivers present: GL left out");
        // SAFETY: as above.
        unsafe { std::env::set_var(EGL_VAR, "/dev/null") };
        set.push(EGL_VAR);
    }
    let _ = SET_BY_US.set(set);
}

/// Variables to remove from the terminals' environment.
pub fn hidden_from_children() -> &'static [&'static str] {
    SET_BY_US.get().map_or(&[], Vec::as_slice)
}

/// Kernel drivers whose GPUs all have a working Vulkan driver.
const VULKAN_SURE: &[&str] = &["i915", "xe", "amdgpu", "nvidia"];

/// DRM GPUs (`cardN`): (kernel driver, awake).
fn drm_gpus(drm: &Path) -> Vec<(String, bool)> {
    let Ok(entries) = std::fs::read_dir(drm) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.strip_prefix("card")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .filter_map(|e| {
            let device = e.path().join("device");
            let driver = std::fs::read_link(device.join("driver")).ok()?;
            let driver = driver.file_name()?.to_string_lossy().into_owned();
            let status =
                std::fs::read_to_string(device.join("power/runtime_status")).unwrap_or_default();
            Some((driver, status.trim() != "suspended"))
        })
        .collect()
}

/// Where the Vulkan loader looks for driver manifests.
fn vulkan_manifest_dirs() -> Vec<PathBuf> {
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut dirs: Vec<PathBuf> = ["/etc/vulkan/icd.d"].iter().map(PathBuf::from).collect();
    dirs.extend(
        data_dirs
            .split(':')
            .map(|d| Path::new(d).join("vulkan/icd.d")),
    );
    if let Some(base) = directories::BaseDirs::new() {
        dirs.push(base.data_dir().join("vulkan/icd.d"));
    }
    dirs
}

/// Every awake GPU is one whose Vulkan driver works, and that driver is installed.
fn vulkan_is_sure(drm: &Path, manifest_dirs: &[PathBuf]) -> bool {
    let manifests: Vec<String> = manifest_dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|entries| entries.flatten())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let awake: Vec<String> = drm_gpus(drm)
        .into_iter()
        .filter(|(_, awake)| *awake)
        .map(|(driver, _)| driver)
        .collect();
    !awake.is_empty()
        && awake.iter().all(|driver| {
            VULKAN_SURE.contains(&driver.as_str())
                && HARDWARE_DRIVERS
                    .iter()
                    .filter(|(_, kernel)| kernel.contains(&driver.as_str()))
                    .any(|(glob, _)| {
                        let needle = glob.trim_matches('*');
                        manifests.iter().any(|m| m.contains(needle))
                    })
        })
}

/// Vulkan driver manifests (globs on their file names) and the kernel drivers of the
/// hardware they run on. Others (llvmpipe, ARM SoCs, anything unknown) are always kept.
const HARDWARE_DRIVERS: &[(&str, &[&str])] = &[
    ("*intel*", &["i915", "xe"]),
    ("*radeon*", &["amdgpu", "radeon"]),
    ("*nouveau*", &["nouveau"]),
    ("*nvidia*", &["nvidia"]),
    ("*asahi*", &["asahi"]),
    ("*virtio*", &["virtio_gpu"]),
    ("*gfxstream*", &["virtio_gpu"]),
];

/// Manifest globs of Vulkan drivers whose hardware has no DRM device here. Empty when
/// no device can be read (then nothing is known, nothing is left out).
fn absent_hardware_drivers(drm: &Path) -> Vec<&'static str> {
    let present: Vec<String> = drm_gpus(drm).into_iter().map(|(d, _)| d).collect();
    if present.is_empty() {
        return Vec::new();
    }
    HARDWARE_DRIVERS
        .iter()
        .filter(|(_, kernel)| !kernel.iter().any(|k| present.iter().any(|p| p == k)))
        .map(|(glob, _)| *glob)
        .collect()
}

/// Vulkan driver manifest globs for the display GPUs that are runtime-suspended and
/// aren't the primary (boot) one.
fn sleeping_secondary_drivers(pci: &Path) -> Vec<&'static str> {
    let Ok(entries) = std::fs::read_dir(pci) else {
        return Vec::new();
    };
    let read = |dir: &Path, name: &str| {
        std::fs::read_to_string(dir.join(name))
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    };
    let mut globs = Vec::new();
    for dev in entries.flatten().map(|e| e.path()) {
        // 0x03xxxx: display controllers (VGA, 3D, other).
        let is_display = read(&dev, "class").starts_with("0x03");
        if !is_display || read(&dev, "boot_vga") == "1" {
            continue;
        }
        if read(&dev, "power/runtime_status") != "suspended" {
            continue;
        }
        let driver = std::fs::read_link(dev.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        let glob = match driver.as_deref() {
            Some("nouveau") => "*nouveau*",
            Some("nvidia") => "*nvidia*",
            Some("amdgpu" | "radeon") => "*radeon*",
            Some("i915" | "xe") => "*intel*",
            _ => continue,
        };
        if !globs.contains(&glob) {
            globs.push(glob);
        }
    }
    globs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(root: &Path, name: &str, class: &str, boot: &str, status: &str, driver: &str) {
        let dev = root.join(name);
        std::fs::create_dir_all(dev.join("power")).unwrap();
        std::fs::create_dir_all(root.join("drivers").join(driver)).unwrap();
        std::fs::write(dev.join("class"), class).unwrap();
        std::fs::write(dev.join("boot_vga"), boot).unwrap();
        std::fs::write(dev.join("power/runtime_status"), status).unwrap();
        std::os::unix::fs::symlink(root.join("drivers").join(driver), dev.join("driver")).unwrap();
    }

    #[test]
    fn only_sleeping_secondary_gpus() {
        let tmp = std::env::temp_dir().join(format!("fenstr-gpu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let pci = tmp.join("devices");
        device(&pci, "0000:00:02.0", "0x030000", "1", "active", "i915");
        device(
            &pci,
            "0000:01:00.0",
            "0x030200",
            "0",
            "suspended",
            "nouveau",
        );
        device(&pci, "0000:02:00.0", "0x030000", "0", "active", "amdgpu");
        device(&pci, "0000:03:00.0", "0x020000", "0", "suspended", "e1000e");
        assert_eq!(sleeping_secondary_drivers(&pci), ["*nouveau*"]);
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// `class/<name>/device/driver` -> `drivers/<driver>`, like `/sys/class/drm`.
    fn card(root: &Path, name: &str, driver: &str) {
        let dev = root.join("class").join(name).join("device");
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::create_dir_all(root.join("drivers").join(driver)).unwrap();
        std::os::unix::fs::symlink(root.join("drivers").join(driver), dev.join("driver")).unwrap();
    }

    #[test]
    fn drivers_of_missing_hardware_are_left_out() {
        let tmp = std::env::temp_dir().join(format!("fenstr-drm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        card(&tmp, "card0", "nouveau");
        card(&tmp, "card1", "i915");
        // A connector: not a GPU.
        std::fs::create_dir_all(tmp.join("class/card1-eDP-1")).unwrap();
        let mut absent = absent_hardware_drivers(&tmp.join("class"));
        absent.sort_unstable();
        assert_eq!(
            absent,
            ["*asahi*", "*gfxstream*", "*nvidia*", "*radeon*", "*virtio*"]
        );
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    fn manifests(root: &Path, names: &[&str]) -> Vec<PathBuf> {
        let dir = root.join("icd.d");
        std::fs::create_dir_all(&dir).unwrap();
        for name in names {
            std::fs::write(dir.join(name), "{}").unwrap();
        }
        vec![dir, root.join("missing")]
    }

    fn suspend(root: &Path, name: &str) {
        let power = root.join("class").join(name).join("device/power");
        std::fs::create_dir_all(&power).unwrap();
        std::fs::write(power.join("runtime_status"), "suspended\n").unwrap();
    }

    #[test]
    fn gl_goes_only_when_vulkan_is_sure() {
        let tmp = std::env::temp_dir().join(format!("fenstr-egl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        // Intel awake + sleeping NVIDIA (nouveau): Intel's Vulkan driver decides.
        let a = tmp.join("a");
        card(&a, "card0", "nouveau");
        suspend(&a, "card0");
        card(&a, "card1", "i915");
        let drm = a.join("class");
        assert!(vulkan_is_sure(
            &drm,
            &manifests(&a, &["intel_icd.json", "lvp_icd.json"])
        ));
        // No Intel Vulkan driver installed: only llvmpipe would be left.
        let b = tmp.join("b");
        card(&b, "card1", "i915");
        assert!(!vulkan_is_sure(
            &b.join("class"),
            &manifests(&b, &["lvp_icd.json"])
        ));
        // An awake nouveau card: its Vulkan driver may not support it.
        let c = tmp.join("c");
        card(&c, "card0", "nouveau");
        card(&c, "card1", "i915");
        let all = ["intel_icd.json", "nouveau_icd.json"];
        assert!(!vulkan_is_sure(&c.join("class"), &manifests(&c, &all)));
        // No GPU listed.
        assert!(!vulkan_is_sure(&tmp.join("none"), &manifests(&tmp, &all)));
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn nothing_is_left_out_when_no_gpu_is_listed() {
        let tmp = std::env::temp_dir().join(format!("fenstr-nodrm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        assert!(absent_hardware_drivers(&tmp).is_empty());
        assert!(absent_hardware_drivers(&tmp.join("missing")).is_empty());
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
