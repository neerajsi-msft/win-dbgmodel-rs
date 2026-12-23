//! DbgEng services for the active debugger target.

use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use widestring::U16CStr;
use windows::Win32::Foundation::E_UNEXPECTED;
use windows::Win32::System::Diagnostics::Debug::Extensions::{
    IDebugAdvanced3, IDebugClient4, IDebugControl, IDebugControl4, DEBUG_CLASS_KERNEL,
    DEBUG_CLASS_USER_WINDOWS, DEBUG_DUMP_ACTIVE, DEBUG_DUMP_DEFAULT, DEBUG_DUMP_FILE_BASE,
    DEBUG_DUMP_FULL, DEBUG_DUMP_SMALL, DEBUG_DUMP_WINDOWS_CE, DEBUG_KERNEL_CONNECTION,
    DEBUG_KERNEL_EXDI_DRIVER, DEBUG_KERNEL_LOCAL, DEBUG_OUTCTL_AMBIENT_TEXT, DEBUG_OUTPUT_NORMAL,
    DEBUG_SYMINFO_IMAGEHLP_MODULEW64, DEBUG_USER_WINDOWS_PROCESS,
    DEBUG_USER_WINDOWS_PROCESS_SERVER,
};
use windows::Win32::System::Diagnostics::Debug::{SymDia, SymPdb, IMAGEHLP_MODULEW64};
use windows_core::{w, Interface, Result, GUID, HRESULT, PCWSTR};

use crate::host::DebugHost;

/// The kind of target currently selected in DbgEng.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TargetKind {
    /// Live process or kernel.
    Live,
    /// Crash dump, including minidumps.
    Dump,
    /// Other targets, such as images and trace logs.
    Other,
}

/// Identity reported by DbgEng for loaded PDB symbols.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PdbIdentity {
    /// PDB 7.0 signature.
    pub guid: GUID,
    /// DBI stream age, not the PDB information stream age.
    pub dbi_age: u32,
    /// The debugger loaded symbols that do not match the image.
    pub unmatched: bool,
}

impl DebugHost {
    fn engine<T: Interface>(&self) -> Result<T> {
        // SAFETY: live receiver; the returned host interface is owned and queried for T.
        unsafe { self.0.GetHostDefinedInterface() }?.cast()
    }

    /// Classifies the active target without switching contexts.
    pub fn current_target_kind(&self) -> Result<TargetKind> {
        let control: IDebugControl = self.engine()?;
        let (mut class, mut qualifier) = (0, 0);
        // SAFETY: live receiver and two writable ULONG slots.
        unsafe { control.GetDebuggeeType(&mut class, &mut qualifier) }?;
        Ok(match (class, qualifier) {
            (
                DEBUG_CLASS_KERNEL,
                DEBUG_KERNEL_CONNECTION | DEBUG_KERNEL_LOCAL | DEBUG_KERNEL_EXDI_DRIVER,
            )
            | (
                DEBUG_CLASS_USER_WINDOWS,
                DEBUG_USER_WINDOWS_PROCESS | DEBUG_USER_WINDOWS_PROCESS_SERVER,
            ) => TargetKind::Live,
            (
                DEBUG_CLASS_KERNEL | DEBUG_CLASS_USER_WINDOWS,
                DEBUG_DUMP_SMALL
                | DEBUG_DUMP_DEFAULT
                | DEBUG_DUMP_FULL
                | DEBUG_DUMP_ACTIVE
                | DEBUG_DUMP_WINDOWS_CE,
            ) => TargetKind::Dump,
            _ => TargetKind::Other,
        })
    }

    /// Returns the active dump's base file, never a supporting page file.
    pub fn current_dump_path(&self) -> Result<Option<PathBuf>> {
        if self.current_target_kind()? != TargetKind::Dump {
            return Ok(None);
        }
        let client: IDebugClient4 = self.engine()?;
        // SAFETY: live receiver; the wrapper supplies the count out parameter.
        let count = unsafe { client.GetNumberDumpFiles() }?;
        for index in 0..count {
            let (mut size, mut kind) = (0, 0);
            // SAFETY: no name buffer on the sizing call; both outputs are writable.
            unsafe { client.GetDumpFileWide(index, None, Some(&mut size), None, &mut kind) }?;
            if kind != DEBUG_DUMP_FILE_BASE || size <= 1 {
                continue;
            }
            let mut name = vec![0; size as usize];
            // SAFETY: the wrapper supplies the slice length in UTF-16 units.
            unsafe {
                client.GetDumpFileWide(index, Some(&mut name), Some(&mut size), None, &mut kind)
            }?;
            if kind != DEBUG_DUMP_FILE_BASE || size as usize > name.len() {
                return Err(E_UNEXPECTED.into());
            }
            let end = name.iter().position(|&c| c == 0).ok_or(E_UNEXPECTED)?;
            let path = PathBuf::from(OsString::from_wide(&name[..end]));
            return Ok(path.is_absolute().then_some(path));
        }
        Ok(None)
    }

    /// Sends literal, non-DML text to the ambient debugger output destination.
    pub fn output(&self, text: &U16CStr) -> Result<()> {
        let control: IDebugControl4 = self.engine()?;
        // The Windows metadata omits the ellipsis on this STDMETHODV slot.
        type Output = unsafe extern "C" fn(*mut c_void, u32, u32, PCWSTR, ...) -> HRESULT;
        // SAFETY: restore the SDK's variadic C calling convention (including on x86).
        let output: Output = unsafe { std::mem::transmute(control.vtable().ControlledOutputWide) };
        // SAFETY: live control, constant format, one matching NUL-terminated wide string.
        unsafe {
            output(
                control.as_raw(),
                DEBUG_OUTCTL_AMBIENT_TEXT,
                DEBUG_OUTPUT_NORMAL,
                w!("%ws"),
                text.as_ptr(),
            )
        }
        .ok()
    }

    /// Queries symbols at a module base in the current target only.
    pub fn current_target_pdb(&self, base: u64) -> Result<Option<PdbIdentity>> {
        let advanced: IDebugAdvanced3 = self.engine()?;
        let size = size_of::<IMAGEHLP_MODULEW64>() as u32;
        let mut info = IMAGEHLP_MODULEW64 {
            SizeOfStruct: size,
            ..Default::default()
        };
        // SAFETY: this selector writes an IMAGEHLP_MODULEW64 into the aligned buffer
        // of exactly that size, with no string output.
        unsafe {
            advanced.GetSymbolInformationWide(
                DEBUG_SYMINFO_IMAGEHLP_MODULEW64,
                base,
                0,
                Some(std::ptr::from_mut(&mut info).cast()),
                size,
                None,
                None,
                None,
            )
        }?;
        if info.BaseOfImage != base
            || (info.SymType != SymPdb && info.SymType != SymDia)
            || info.LoadedPdbName[0] == 0
            || info.PdbSig70 == GUID::zeroed()
        {
            return Ok(None);
        }
        Ok(Some(PdbIdentity {
            guid: info.PdbSig70,
            dbi_age: info.PdbAge,
            unmatched: info.PdbUnmatched.as_bool(),
        }))
    }
}
