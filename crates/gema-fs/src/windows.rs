use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    LocalFree, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    SetNamedSecurityInfoW, SetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    GetSecurityDescriptorDacl, GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetVolumeInformationByHandleW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_WRITE_DATA, OPEN_ALWAYS, OPEN_EXISTING, WRITE_DAC,
};
use windows_sys::Win32::System::SystemServices::FILE_PERSISTENT_ACLS;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::CreateMode;

const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

/// Paths this long need the `\\?\` form.
const LONG_PATH: usize = 240;

/// Memory that Windows allocated for us.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a function documented to need LocalFree.
        unsafe { LocalFree(self.0) };
    }
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn check_code(code: u32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
    let path = std::path::absolute(path)?;
    let mut units: Vec<u16> = path.as_os_str().encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path contains a NUL character",
        ));
    }
    if units.len() >= LONG_PATH && units.get(1) == Some(&u16::from(b':')) {
        units.splice(0..0, r"\\?\".encode_utf16());
    }
    units.push(0);
    Ok(units)
}

/// Reads a NUL-terminated string.
///
/// # Safety
/// `text` must point to one.
unsafe fn read_wide(text: *const u16) -> String {
    let mut len = 0;
    // SAFETY: the caller promises a terminator, so every unit up to it is readable.
    let units = unsafe {
        while *text.add(len) != 0 {
            len += 1;
        }
        std::slice::from_raw_parts(text, len)
    };
    String::from_utf16_lossy(units)
}

/// The account this process runs as, such as `S-1-5-21-...`.
fn current_user_sid() -> io::Result<String> {
    let mut token: HANDLE = null_mut();
    // SAFETY: `token` is a valid place for the result.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    // SAFETY: the call succeeded, so we own this handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };

    // u64 for alignment. A TOKEN_USER with the longest SID needs 84 bytes.
    let mut buffer = [0u64; 32];
    let mut len = 0;
    // SAFETY: the buffer is writable and its size in bytes is passed along.
    check(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut len,
        )
    })?;
    // SAFETY: the call succeeded, so the buffer starts with an aligned TOKEN_USER
    // whose SID points into the same buffer.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    let mut text = null_mut();
    // SAFETY: `sid` is valid while `buffer` lives.
    check(unsafe { ConvertSidToStringSidW(sid, &mut text) })?;
    let _free = Local(text.cast());
    // SAFETY: Windows returned a terminated string.
    Ok(unsafe { read_wide(text) })
}

/// Full control for the current user and SYSTEM, nothing from the parent folder.
struct Private(Local);

impl Private {
    fn new(directory: bool) -> io::Result<Self> {
        let inherit = if directory { "OICI" } else { "" };
        let user = current_user_sid()?;
        let text = wide(&format!(
            "D:P(A;{inherit};FA;;;{user})(A;{inherit};FA;;;SY)"
        ));
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: `text` is terminated and `descriptor` takes the result.
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        })?;
        Ok(Self(Local(descriptor)))
    }

    fn acl(&self) -> io::Result<*const ACL> {
        let (mut present, mut defaulted) = (0, 0);
        let mut acl = null_mut();
        // SAFETY: the descriptor is valid while `self` lives.
        check(unsafe {
            GetSecurityDescriptorDacl(self.0 .0, &mut present, &mut acl, &mut defaulted)
        })?;
        // No list at all would allow everyone.
        if present == 0 || acl.is_null() {
            return Err(io::Error::other("the access list is missing"));
        }
        Ok(acl)
    }
}

/// Fails before anything is created on a drive that has no access lists.
pub fn check_support(path: &Path) -> io::Result<()> {
    let path = std::path::absolute(path)?;
    let existing = path
        .ancestors()
        .find(|p| p.exists())
        .ok_or(io::ErrorKind::NotFound)?;
    let name = wide_path(existing)?;
    // SAFETY: `name` is terminated; no access is requested, only a handle.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            0,
            SHARE_ALL,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: we just opened it.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut flags = 0;
    // SAFETY: the handle is open; unused results may be null.
    check(unsafe {
        GetVolumeInformationByHandleW(
            handle.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &mut flags,
            null_mut(),
            0,
        )
    })?;
    if flags & FILE_PERSISTENT_ACLS == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this drive cannot restrict who reads the file; choose a folder on an NTFS drive",
        ));
    }
    Ok(())
}

fn restrict_named(path: &Path, directory: bool) -> io::Result<()> {
    let name = wide_path(path)?;
    let private = Private::new(directory)?;
    // SAFETY: `name` is terminated and the list lives until `private` drops.
    check_code(unsafe {
        SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            private.acl()?,
            null(),
        )
    })
}

pub fn restrict_dir(path: &Path) -> io::Result<()> {
    restrict_named(path, true)
}

pub fn restrict_file(path: &Path) -> io::Result<()> {
    std::fs::metadata(path)?;
    check_support(path)?;
    restrict_named(path, false)
}

pub fn restrict_open_file(file: &File) -> io::Result<()> {
    let private = Private::new(false)?;
    // SAFETY: the handle is open with WRITE_DAC and the list outlives the call.
    check_code(unsafe {
        SetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            private.acl()?,
            null(),
        )
    })
}

/// Opens `path` and says whether this call created it. A new file is private
/// from the start: nobody can open it before its access list is set.
pub fn open(path: &Path, mode: CreateMode) -> io::Result<(File, bool)> {
    let name = wide_path(path)?;
    let private = Private::new(false)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: private.0 .0,
        bInheritHandle: 0,
    };
    let (access, disposition) = match mode {
        CreateMode::Truncate => (FILE_GENERIC_WRITE, OPEN_ALWAYS),
        // Without FILE_WRITE_DATA every write goes to the end.
        CreateMode::Append => (FILE_GENERIC_WRITE & !FILE_WRITE_DATA, OPEN_ALWAYS),
        CreateMode::CreateNew => (FILE_GENERIC_WRITE, CREATE_NEW),
    };
    // SAFETY: `name` is terminated; `attributes` and its descriptor outlive the call.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            access | WRITE_DAC,
            SHARE_ALL,
            &attributes,
            disposition,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    let last = io::Error::last_os_error();
    if handle == INVALID_HANDLE_VALUE {
        return Err(last);
    }
    let created = last.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32);
    // SAFETY: we just opened it.
    Ok((unsafe { File::from_raw_handle(handle) }, created))
}

#[cfg(any(test, feature = "test-utils"))]
pub fn check_private(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW,
    };

    fn describe(descriptor: PSECURITY_DESCRIPTOR) -> io::Result<String> {
        let mut text = null_mut();
        // SAFETY: the callers pass a descriptor that is still alive.
        check(unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                null_mut(),
            )
        })?;
        let _free = Local(text.cast());
        // SAFETY: Windows returned a terminated string.
        Ok(unsafe { read_wide(text) })
    }
    /// Splits `D:P(entry)(entry)` into the flags and the sorted entries.
    fn parts(text: &str) -> (String, Vec<String>) {
        let (flags, entries) = text.split_once('(').unwrap_or((text, ""));
        let mut entries: Vec<_> = entries
            .trim_end_matches(')')
            .split(")(")
            .map(String::from)
            .collect();
        entries.sort();
        (flags.to_string(), entries)
    }
    fn read(path: &Path) -> io::Result<(String, String)> {
        let name = wide_path(path)?;
        let mut descriptor = null_mut();
        // SAFETY: `name` is terminated and `descriptor` takes the result.
        check_code(unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            )
        })?;
        let descriptor = Local(descriptor);
        // Compared as Windows writes it, because it shortens well-known accounts.
        let expected = Private::new(path.is_dir())?;
        Ok((describe(descriptor.0)?, describe(expected.0 .0)?))
    }

    let (found, expected) = read(path).map_err(|err| err.to_string())?;
    let ((flags, entries), (_, wanted)) = (parts(&found), parts(&expected));
    let protected = flags.contains('P');
    let inherited = entries
        .iter()
        .all(|e| e.split(';').nth(1).is_some_and(|f| f.ends_with("ID")));
    let mut plain: Vec<_> = entries.iter().map(|e| e.replacen("ID;", ";", 1)).collect();
    plain.sort();
    if plain == wanted && (protected || inherited) {
        Ok(())
    } else {
        Err(format!("{found}, expected {expected}"))
    }
}
