// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Port of C# `PlatformUtilities`.

pub struct PlatformUtilities;

impl PlatformUtilities {
    /// Port of `PlatformUtilities.SetExecutable`.
    #[cfg(unix)]
    pub fn set_executable(path: &str, value: bool) {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = std::fs::metadata(path) {
            let mut permissions = metadata.permissions();
            let mode = permissions.mode();
            let new_mode = if value {
                mode | 0o111
            } else {
                mode & !0o111
            };
            permissions.set_mode(new_mode);
            let _ = std::fs::set_permissions(path, permissions);
        }
    }

    #[cfg(not(unix))]
    pub fn set_executable(_path: &str, _value: bool) {}
}
