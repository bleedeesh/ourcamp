//! TEMPORARY (ADR-0089): crashes on purpose to check that CI catches the dump. Removed in the
//! next commit.

#[cfg(windows)]
#[test]
fn crash_on_purpose() {
    let nowhere = std::ptr::with_exposed_provenance_mut::<u8>(16);
    // SAFETY: none — an access violation is the point.
    unsafe { nowhere.write_volatile(1) };
}
