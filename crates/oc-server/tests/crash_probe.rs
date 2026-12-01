//! TEMPORARY (ADR-0089): crashes on purpose to check that CI catches the dump. Removed before
//! the merge.

#[cfg(windows)]
#[test]
fn crash_on_purpose() {
    use std::io::Write;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetErrorMode() -> u32;
    }
    // Straight to stderr: the harness captures only the print macros.
    let mut err = std::io::stderr();
    // SAFETY: no arguments, reads the process's error mode.
    let mode = unsafe { GetErrorMode() };
    let _ = writeln!(err, "probe: error mode {mode:#x} (0x2 = SEM_NOGPFAULTERRORBOX)");
    for args in [
        &["query", r"HKLM\SOFTWARE\Microsoft\Windows\Windows Error Reporting", "/s"][..],
        &["query", r"HKLM\SOFTWARE\Policies\Microsoft\Windows\Windows Error Reporting", "/s"][..],
    ] {
        if let Ok(out) = std::process::Command::new("reg").args(args).output() {
            let _ = err.write_all(&out.stdout);
            let _ = err.write_all(&out.stderr);
        }
    }
    if let Ok(out) = std::process::Command::new("sc").args(["qc", "WerSvc"]).output() {
        let _ = err.write_all(&out.stdout);
    }
    let _ = err.flush();

    let nowhere = std::ptr::with_exposed_provenance_mut::<u8>(16);
    // SAFETY: none — an access violation is the point.
    unsafe { nowhere.write_volatile(1) };
}
