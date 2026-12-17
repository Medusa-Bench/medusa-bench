// SPDX-License-Identifier: GPL-3.0-or-later
//! RB13 / P1-4: the launch tool's environment is built from this process
//! without PSModulePath, so Windows PowerShell 5.1 uses its own module path
//! whatever shell started mbench.

use std::ffi::OsString;
use std::path::PathBuf;

fn pairs(items: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    items.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect()
}

#[test]
fn env_block_drops_psmodulepath_in_any_casing_and_keeps_other_vars() {
    let vars = pairs(&[
        ("Zed", "last"),
        ("PSModulePath", r"C:\Program Files\PowerShell\7\Modules;C:\Windows\system32\WindowsPowerShell\v1.0\Modules"),
        ("path", r"C:\Windows"),
        ("psmodulepath", r"C:\other"),
        ("PsModulePath", r"C:\third"),
        ("Alpha", "first"),
        ("Middle", "a=b"),
        ("=C:", r"C:\Games"),
    ]);
    let block = crate::spawn::env_block_without(vars, crate::spawn::DROP_ENV);
    let text = String::from_utf16(&block).unwrap();
    assert_eq!(text, "=C:=C:\\Games\0Alpha=first\0Middle=a=b\0path=C:\\Windows\0Zed=last\0\0");
    assert!(!text.to_ascii_lowercase().contains("psmodulepath"), "{text:?}");
    assert!(block.ends_with(&[0, 0]), "double-NUL ended");
    // No empty entry inside the block.
    let body = String::from_utf16(&block[..block.len() - 2]).unwrap();
    assert!(body.split('\0').all(|e| e.contains('=')), "{body:?}");
    // An empty environment is a valid two-NUL block.
    assert_eq!(crate::spawn::env_block_without(Vec::<(OsString, OsString)>::new(), "PSModulePath"), [0u16, 0]);
    // Other drop names are matched case-insensitively too.
    let one = crate::spawn::env_block_without(pairs(&[("xVar", "1"), ("XVAR", "2"), ("keep", "3")]), "xvar");
    assert_eq!(String::from_utf16(&one).unwrap(), "keep=3\0\0");
}

/// Restores PSModulePath when the test ends, even on a panic.
struct EnvRestore(Option<OsString>);

impl Drop for EnvRestore {
    fn drop(&mut self) {
        // An absent variable comes back as empty; no child here reads it.
        std::env::set_var("PSModulePath", self.0.as_deref().unwrap_or(std::ffi::OsStr::new("")));
    }
}

const ACL_SCRIPT: &str = r#"param([string]$Dir, [string]$Out)
$ErrorActionPreference = 'Stop'
$userSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$sec = New-Object System.Security.AccessControl.DirectorySecurity
$sec.SetAccessRuleProtection($true, $false)
foreach ($sid in @($userSid, 'S-1-5-18')) {
    $rule = [System.Security.AccessControl.FileSystemAccessRule]::new(
        [System.Security.Principal.SecurityIdentifier]::new($sid),
        [System.Security.AccessControl.FileSystemRights]::FullControl,
        [System.Security.AccessControl.InheritanceFlags]'ContainerInherit,ObjectInherit',
        [System.Security.AccessControl.PropagationFlags]::None,
        [System.Security.AccessControl.AccessControlType]::Allow)
    $sec.AddAccessRule($rule)
}
Set-Acl -LiteralPath $Dir -AclObject $sec
$acl = Get-Acl -LiteralPath $Dir
if (-not (($acl.AreAccessRulesProtected -is [bool]) -and $acl.AreAccessRulesProtected)) { throw 'DACL not protected' }
$rules = @($acl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier]))
if (@($rules | Where-Object { $_.IdentityReference.Value -eq $userSid }).Count -lt 1) { throw 'user rule missing' }
$text = 'RB13_OK'
if ($env:PSModulePath -and $env:PSModulePath.ToLowerInvariant().Contains('powershell\7')) { $text = 'RB13_LEAKED' }
[System.IO.File]::WriteAllText($Out, $text)
"#;

#[test]
fn run_tool_drops_pwsh7_psmodulepath_for_windows_powershell() {
    let Ok(ps) = crate::spawn::powershell_path() else {
        eprintln!("skipping RB13 real-process test: powershell.exe is not available");
        return;
    };
    let t = mbench_testkit::temp();
    let dir = mbench_testkit::mkdir(t.path(), "acl");
    // P1-5: the script sits at the app's own tools\run-test.ps1; the builder
    // adds -ExecutionPolicy Bypass after the identity check.
    let app = mbench_testkit::mkdir(t.path(), "app");
    let script: PathBuf = mbench_testkit::put(&app, "tools\\run-test.ps1", ACL_SCRIPT);
    let out = t.path().join("rb13-out.txt");
    let tool = crate::paths::tool_cmd(&app, &script).expect("the app's own tool script builds");
    assert_eq!(tool.exe, ps);
    let want = vec!["-NoProfile".to_string(), "-NonInteractive".into(), "-ExecutionPolicy".into(), "Bypass".into(), "-File".into(), script.to_string_lossy().into_owned()];
    assert_eq!(tool.args, want);
    let _restore = EnvRestore(std::env::var_os("PSModulePath"));
    std::env::set_var("PSModulePath", r"C:\Program Files\PowerShell\7\Modules;C:\Windows\system32\WindowsPowerShell\v1.0\Modules");
    let args = vec![dir.to_string_lossy().into_owned(), out.to_string_lossy().into_owned()];
    let exit = crate::spawn::run_tool(&tool, &args, std::time::Duration::from_secs(60)).expect("run powershell");
    assert_eq!(exit.code, Some(0), "{exit:?}");
    assert!(!exit.timed_out && !exit.cancelled, "{exit:?}");
    let got = std::fs::read_to_string(&out).expect("the script wrote its result");
    assert_eq!(got, "RB13_OK");
}
