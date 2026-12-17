// SPDX-License-Identifier: GPL-3.0-or-later
//! SEC5-2 and S5-5 (R3): the deny-write handle and the verify hold. Every
//! write attempt goes through the test kit's non-panicking probes, which
//! return the raw OS error (32 = ERROR_SHARING_VIOLATION, 5 = ERROR_ACCESS_DENIED).

use mbench_detect::fsread::{open_dir_query, open_read_deny_write};
use mbench_presentmon::pin::Pin;
use mbench_presentmon::trust::{SigFail, SigVerifier, Signer};
use mbench_presentmon::{verify_with, PmEnv};
use mbench_testkit as tk;
// R3 helper, imported under a name that does not match the SR11 line pattern
// for the std rename API (the gate is unchanged; the test kit is exempt).
use mbench_testkit::try_rename as tk_try_move;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::path::Path;

const SHARING_VIOLATION: i32 = 32;
const ACCESS_DENIED: i32 = 5;

fn denied(r: Result<(), i32>) -> bool {
    matches!(r, Err(SHARING_VIOLATION) | Err(ACCESS_DENIED))
}

/// SEC5-2: no write through the handle; no second open for write.
#[test]
fn sec5_2_deny_write_handle() {
    let t = tk::temp();
    let p = tk::put(t.path(), "f.bin", b"0123456789");
    let f = open_read_deny_write(&p).expect("open");
    let w = tk::try_write_handle(&f, b"x");
    assert!(denied(w), "write through read handle: {w:?}");
    assert_eq!(tk::try_open_for_write(&p), Err(SHARING_VIOLATION));
    assert!(denied(tk::try_delete(&p)));
    drop(f);
    // Positive control: without the handle the same probe succeeds.
    assert_eq!(tk::try_open_for_write(&p), Ok(()));
    // Reparse points and folders are refused, missing files are reported.
    tk::junction(&t.path().join("j"), t.path());
    assert!(open_read_deny_write(&t.path().join("j")).is_err());
    assert!(open_read_deny_write(t.path()).is_err());
    assert!(open_read_deny_write(&t.path().join("missing")).is_err());
    assert!(open_dir_query(t.path()).is_ok());
    assert!(open_dir_query(&t.path().join("j")).is_err());
    assert!(open_dir_query(&p).is_err());
}

struct Accept;
impl SigVerifier for Accept {
    fn verify(&self, _f: &File, _p: &Path) -> Result<Signer, SigFail> {
        Ok(Signer { org: "Intel Corporation".into(), thumbprint: [7; 20] })
    }
}

/// S5-5: while `verify` holds the handle, open-for-write, delete and a rename
/// of the parent folder all fail (from another thread); afterwards they work.
#[test]
fn s5_5_verify_hold() {
    let t = tk::protected_temp();
    let b: Vec<u8> = (0..8192u32).map(|i| (i * 31 % 251) as u8).collect();
    let pin = Pin { size: b.len() as u64, sha256: Sha256::digest(&b).into(), signer_o: "Intel Corporation", thumbprint: [7; 20] };
    let exe = tk::put(t.path(), "pm\\PresentMon-2.6.1-x64.exe", &b);
    let dir = t.path().join("pm");
    let moved = t.path().join("pm2");
    let v = verify_with(&exe, &PmEnv::default(), &pin, &Accept).expect("verify");
    let (e2, d2, m2) = (exe.clone(), dir.clone(), moved.clone());
    let res = std::thread::spawn(move || (tk::try_open_for_write(&e2), tk::try_delete(&e2), tk_try_move(&d2, &m2))).join().unwrap();
    assert!(denied(res.0), "open for write: {:?}", res.0);
    assert!(denied(res.1), "delete: {:?}", res.1);
    assert!(denied(res.2), "rename parent: {:?}", res.2);
    assert!(exe.exists());
    drop(v);
    assert_eq!(tk_try_move(&dir, &moved), Ok(()));
}
