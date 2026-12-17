// SPDX-License-Identifier: GPL-3.0-or-later
//! V1-1 test fakes for `mbench-sweep` (SECV11-D1-1): the passing arm gate
//! (injected at library level only, never selectable in the binary), the
//! fake launch tool and a fake `larp.exe` sleeper.

use crate::procs::helper_exe;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// The passing fake arm gate (the shape of `mbench_sweep::armgate::ArmGateSeam`).
pub fn passing_arm_gate() -> Result<(), &'static str> {
    Ok(())
}

/// The fake launch tool exe.
pub fn fake_tool() -> PathBuf {
    helper_exe("fake-sweep-tool")
}

/// A sleeping process whose image is `<root>\bin\larp.exe` (a copy of the
/// sleeper helper). Killed and reaped on drop.
pub struct FakeLarp(Child);

impl FakeLarp {
    /// The copy path for `root`, created if absent.
    pub fn exe(root: &Path) -> PathBuf {
        let p = root.join("bin").join("larp.exe");
        if !p.exists() {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::copy(helper_exe("mbench-sleeper"), &p).unwrap();
        }
        p
    }

    pub fn start(root: &Path, secs: u64) -> FakeLarp {
        let c = Command::new(FakeLarp::exe(root)).arg(secs.to_string()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("spawn fake larp");
        FakeLarp(c)
    }

    pub fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for FakeLarp {
    fn drop(&mut self) {
        self.kill();
    }
}
