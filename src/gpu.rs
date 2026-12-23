//! Keeps a sleeping secondary GPU asleep while the window opens.
//!
//! GPUI enumerates every Vulkan device before it picks the one the compositor uses.
//! On a laptop with a discrete GPU in runtime suspend (Intel + NVIDIA, say), that
//! enumeration wakes the discrete GPU: about 1.5 s before the first frame (measured:
//! 2 s → 0.24 s without it), and power. GPUI would not render on it anyway: a GPU the
//! compositor used would not be asleep. So the Vulkan drivers of sleeping, non-primary
//! GPUs are left out of Fenstr's own process (`VK_LOADER_DRIVERS_DISABLE`), never out of
//! the programs run in its terminals (see [`hidden_from_children`]).

use std::path::Path;
use std::sync::OnceLock;

const VAR: &str = "VK_LOADER_DRIVERS_DISABLE";

/// Whether Fenstr set [`VAR`] (then terminals must not inherit it).
static SET_BY_US: OnceLock<bool> = OnceLock::new();

/// Call first thing in `main`, before any thread starts (it changes the environment).
pub fn keep_sleeping_gpus_asleep() {
    let set = std::env::var_os(VAR).is_none() && {
        let globs = sleeping_secondary_drivers(Path::new("/sys/bus/pci/devices"));
        if !globs.is_empty() {
            tracing::debug!(?globs, "leaving sleeping GPUs out of Vulkan");
            // SAFETY: called at the start of `main`, before any other thread exists.
            unsafe { std::env::set_var(VAR, globs.join(",")) };
        }
        !globs.is_empty()
    };
    let _ = SET_BY_US.set(set);
}

/// Variables to remove from the terminals' environment.
pub fn hidden_from_children() -> &'static [&'static str] {
    if SET_BY_US.get().copied().unwrap_or(false) {
        &[VAR]
    } else {
        &[]
    }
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
}
