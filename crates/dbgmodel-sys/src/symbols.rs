//! Debug host symbol interfaces.

use std::ops::Deref;

use widestring::U16CStr;
use windows::Win32::System::Diagnostics::Debug::Extensions::{
    ArrayDimension, CallingConventionKind, IDebugHostBaseClass, IDebugHostConstant,
    IDebugHostField, IDebugHostModule, IDebugHostModule2, IDebugHostSymbol, IDebugHostSymbol2,
    IDebugHostSymbolEnumerator, IDebugHostType, IDebugHostType2, IntrinsicKind, LanguageKind,
    Location, LocationKind, PointerKind, SymbolKind, TypeKind, VarArgsKind,
};
use windows::Win32::System::Variant::VARENUM;
use windows_core::{Interface, PCWSTR};

use crate::error::{enumeration_step, required, ModelErrorKind};
use crate::host::HostContext;
use crate::variant::IntrinsicVariant;
use crate::Intrinsic;

/// An owned `IDebugHostSymbol` reference.
#[repr(transparent)]
#[derive(Clone, Debug)]
pub struct HostSymbol(pub(crate) IDebugHostSymbol);

impl HostSymbol {
    fn from_ref(symbol: &IDebugHostSymbol) -> &Self {
        // SAFETY: HostSymbol is transparent over IDebugHostSymbol, so this is
        // a borrowed view of the same live COM reference, with no AddRef.
        unsafe { &*(symbol as *const IDebugHostSymbol).cast::<Self>() }
    }

    /// Returns this symbol's name.
    pub fn name(&self) -> windows_core::Result<String> {
        // SAFETY: live receiver; windows-rs adopts the [out] BSTR.
        unsafe { self.0.GetName() }.map(|name| name.to_string())
    }

    /// Returns the kind of this symbol.
    pub fn symbol_kind(&self) -> windows_core::Result<SymbolKind> {
        // SAFETY: live receiver; the result is copied plain data.
        unsafe { self.0.GetSymbolKind() }
    }

    /// Returns the debugger host context associated with this symbol.
    pub fn context(&self) -> windows_core::Result<HostContext> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.GetContext() }.map(HostContext)
    }

    /// Returns the native type associated with this symbol, if any.
    pub fn type_info(&self) -> windows_core::Result<HostType> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.GetType() }.map(HostType)
    }

    /// Returns the module containing this symbol.
    pub fn containing_module(&self) -> windows_core::Result<HostModule> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.GetContainingModule() }.map(HostModule)
    }

    /// Returns the language of this symbol.
    pub fn language(&self) -> windows_core::Result<LanguageKind> {
        let symbol: IDebugHostSymbol2 = self.0.cast()?;
        // SAFETY: `symbol` is a live reference queried from the receiver; the result is copied plain data.
        unsafe { symbol.GetLanguage() }
    }

    /// Enumerates children of the given kind, optionally restricted to a name.
    pub fn enumerate_children(
        &self,
        kind: SymbolKind,
        name: Option<&U16CStr>,
    ) -> windows_core::Result<HostSymbolEnumerator> {
        let name = name.map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr()));
        // SAFETY: live receiver; `kind` is copied, `name` is null or a NUL-terminated borrowed string
        // that outlives the call, and windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.EnumerateChildren(kind, name) }.map(HostSymbolEnumerator)
    }

    /// Compares this symbol with another symbol using the specified flags.
    pub fn compare_against(&self, other: &HostSymbol, flags: u32) -> windows_core::Result<bool> {
        // SAFETY: live receiver; `other` is borrowed for the call and the result is a copied bool.
        unsafe { self.0.CompareAgainst(&other.0, flags) }
    }

    /// Queries this symbol for an owned type interface.
    pub fn as_type(&self) -> windows_core::Result<HostType> {
        self.0.cast().map(HostType)
    }

    /// Queries this symbol for an owned module interface.
    pub fn as_module(&self) -> windows_core::Result<HostModule> {
        self.0.cast().map(HostModule)
    }

    /// Queries this symbol for an owned field interface.
    pub fn as_field(&self) -> windows_core::Result<HostField> {
        self.0.cast().map(HostField)
    }

    /// Queries this symbol for an owned constant interface.
    pub fn as_constant(&self) -> windows_core::Result<HostConstant> {
        self.0.cast().map(HostConstant)
    }

    /// Queries this symbol for an owned base class interface.
    pub fn as_base_class(&self) -> windows_core::Result<HostBaseClass> {
        self.0.cast().map(HostBaseClass)
    }
}

/// An owned `IDebugHostSymbolEnumerator` reference.
#[repr(transparent)]
pub struct HostSymbolEnumerator(pub(crate) IDebugHostSymbolEnumerator);

impl HostSymbolEnumerator {
    pub(crate) fn from_ref(enumerator: &IDebugHostSymbolEnumerator) -> &Self {
        // SAFETY: HostSymbolEnumerator is transparent over IDebugHostSymbolEnumerator,
        // so this borrows the same live COM reference.
        unsafe { &*std::ptr::from_ref(enumerator).cast::<Self>() }
    }

    /// Resets the enumeration to the beginning.
    pub fn reset(&self) -> windows_core::Result<()> {
        // SAFETY: live receiver; there are no arguments or outputs.
        unsafe { self.0.Reset() }
    }

    /// Returns the next symbol, or `None` when the enumeration is exhausted.
    pub fn get_next(&self) -> windows_core::Result<Option<HostSymbol>> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        enumeration_step(unsafe { self.0.GetNext() }).map(|symbol| symbol.map(HostSymbol))
    }
}

impl IntoIterator for HostSymbolEnumerator {
    type Item = windows_core::Result<HostSymbol>;
    type IntoIter = HostSymbols;

    fn into_iter(self) -> HostSymbols {
        HostSymbols {
            enumerator: self,
            done: false,
        }
    }
}

/// An iterator over the remaining symbols of a [`HostSymbolEnumerator`].
///
/// It ends after the last symbol or after yielding the first error.
pub struct HostSymbols {
    enumerator: HostSymbolEnumerator,
    done: bool,
}

impl Iterator for HostSymbols {
    type Item = windows_core::Result<HostSymbol>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let next = self.enumerator.get_next().transpose();
        self.done = !matches!(next, Some(Ok(_)));
        next
    }
}

impl std::iter::FusedIterator for HostSymbols {}

/// An owned `IDebugHostType` reference.
///
/// Dereferences to its base `HostSymbol` as a borrowed view; using the symbol
/// methods does not AddRef the underlying COM interface.
#[repr(transparent)]
#[derive(Clone, Debug)]
pub struct HostType(pub(crate) IDebugHostType);

impl Deref for HostType {
    type Target = HostSymbol;

    fn deref(&self) -> &Self::Target {
        let symbol: &IDebugHostSymbol = &self.0;
        HostSymbol::from_ref(symbol)
    }
}

impl HostType {
    /// Returns this type's kind.
    pub fn type_kind(&self) -> windows_core::Result<TypeKind> {
        // SAFETY: live receiver; the result is copied plain data.
        unsafe { self.0.GetTypeKind() }
    }

    /// Returns the size of this type in bytes.
    pub fn size(&self) -> windows_core::Result<u64> {
        // SAFETY: live receiver; the result is copied plain data.
        unsafe { self.0.GetSize() }
    }

    /// Returns the base type of this type.
    pub fn base_type(&self) -> windows_core::Result<HostType> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.GetBaseType() }.map(HostType)
    }

    /// Returns the member type of this type.
    pub fn member_type(&self) -> windows_core::Result<HostType> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.GetMemberType() }.map(HostType)
    }

    /// Returns a hash code for this type.
    pub fn hash_code(&self) -> windows_core::Result<u32> {
        // SAFETY: live receiver; the result is copied plain data.
        unsafe { self.0.GetHashCode() }
    }

    /// Returns the kind of pointer represented by this type.
    pub fn pointer_kind(&self) -> windows_core::Result<PointerKind> {
        // SAFETY: live receiver; the result is copied plain data.
        unsafe { self.0.GetPointerKind() }
    }

    /// Creates a pointer type pointing to this type.
    pub fn pointer_to(&self, kind: PointerKind) -> windows_core::Result<HostType> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.CreatePointerTo(kind) }.map(HostType)
    }

    /// Creates an array type with this type as its element type.
    pub fn array_of(&self, dimensions: &[ArrayDimension]) -> windows_core::Result<HostType> {
        // SAFETY: live receiver; windows-rs passes `dimensions`' length and pointer, and adopts the AddRef'd [out] interface.
        unsafe { self.0.CreateArrayOf(dimensions) }.map(HostType)
    }

    /// Returns the dimensions of this array type.
    pub fn array_dimensions(&self) -> windows_core::Result<Vec<ArrayDimension>> {
        // SAFETY: live receiver; the result is copied plain data.
        let count = unsafe { self.0.GetArrayDimensionality() }?;
        let count =
            usize::try_from(count).map_err(|_| ModelErrorKind::Failed.into_windows_error())?;
        let mut dimensions = vec![ArrayDimension::default(); count];
        // SAFETY: live receiver; windows-rs passes the buffer's length, and `ArrayDimension` is plain data written in place.
        unsafe { self.0.GetArrayDimensions(&mut dimensions) }?;
        Ok(dimensions)
    }

    /// Returns this function type's calling convention.
    pub fn function_calling_convention(&self) -> windows_core::Result<CallingConventionKind> {
        // SAFETY: live receiver; the result is copied plain data.
        unsafe { self.0.GetFunctionCallingConvention() }
    }

    /// Returns this function type's return type.
    pub fn function_return_type(&self) -> windows_core::Result<HostType> {
        // SAFETY: live receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { self.0.GetFunctionReturnType() }.map(HostType)
    }

    /// Returns this function type's parameter types.
    pub fn function_parameter_types(&self) -> windows_core::Result<Vec<HostType>> {
        // SAFETY: live receiver; the result is copied plain data.
        let count = unsafe { self.0.GetFunctionParameterTypeCount() }?;
        (0..count)
            // SAFETY: live receiver; `index` is copied and windows-rs adopts the AddRef'd [out] interface.
            .map(|index| unsafe { self.0.GetFunctionParameterTypeAt(index) }.map(HostType))
            .collect()
    }

    /// Returns whether this type has generic arguments.
    pub fn is_generic(&self) -> windows_core::Result<bool> {
        // SAFETY: live receiver; the result is copied plain data.
        unsafe { self.0.IsGeneric() }
    }

    /// Returns this type's generic arguments.
    pub fn generic_arguments(&self) -> windows_core::Result<Vec<HostSymbol>> {
        // SAFETY: live receiver; the result is copied plain data.
        let count = unsafe { self.0.GetGenericArgumentCount() }?;
        (0..count)
            // SAFETY: live receiver; `index` is copied and windows-rs adopts the AddRef'd [out] interface.
            .map(|index| unsafe { self.0.GetGenericArgumentAt(index) }.map(HostSymbol))
            .collect()
    }

    /// Returns the intrinsic kind and its VARIANT type tag, not its byte size.
    /// Use [`size`](Self::size) for the size in bytes.
    pub fn intrinsic_type(&self) -> windows_core::Result<(IntrinsicKind, VARENUM)> {
        let mut kind = IntrinsicKind::default();
        let mut variant_type = 0;
        // SAFETY: live receiver; both out pointers address writable plain data.
        unsafe {
            self.0
                .GetIntrinsicType(Some(&mut kind), Some(&mut variant_type))
        }?;
        Ok((kind, VARENUM(variant_type)))
    }

    /// Returns the least significant bit and length of this bit field.
    pub fn bit_field(&self) -> windows_core::Result<(u32, u32)> {
        let mut lsb = 0;
        let mut length = 0;
        // SAFETY: live receiver; both out pointers address writable plain data.
        unsafe { self.0.GetBitField(&mut lsb, &mut length) }?;
        Ok((lsb, length))
    }

    /// Returns whether this type is a typedef.
    pub fn is_typedef(&self) -> windows_core::Result<bool> {
        let ty: IDebugHostType2 = self.0.cast()?;
        // SAFETY: `ty` is a live reference queried from the receiver; the result is copied plain data.
        unsafe { ty.IsTypedef() }
    }

    /// Returns the direct base type of this typedef.
    pub fn typedef_base_type(&self) -> windows_core::Result<HostType> {
        let ty: IDebugHostType2 = self.0.cast()?;
        // SAFETY: `ty` is a live reference queried from the receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { ty.GetTypedefBaseType() }?.cast().map(HostType)
    }

    /// Returns the final non-typedef base type of this typedef.
    pub fn typedef_final_base_type(&self) -> windows_core::Result<HostType> {
        let ty: IDebugHostType2 = self.0.cast()?;
        // SAFETY: `ty` is a live reference queried from the receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { ty.GetTypedefFinalBaseType() }?
            .cast()
            .map(HostType)
    }

    /// Returns this function type's varargs kind.
    pub fn function_varargs_kind(&self) -> windows_core::Result<VarArgsKind> {
        let ty: IDebugHostType2 = self.0.cast()?;
        // SAFETY: `ty` is a live reference queried from the receiver; the result is copied plain data.
        unsafe { ty.GetFunctionVarArgsKind() }
    }

    /// Returns the instance pointer type of this function type.
    pub fn function_instance_pointer_type(&self) -> windows_core::Result<HostType> {
        let ty: IDebugHostType2 = self.0.cast()?;
        // SAFETY: `ty` is a live reference queried from the receiver; windows-rs adopts the AddRef'd [out] interface.
        unsafe { ty.GetFunctionInstancePointerType() }?
            .cast()
            .map(HostType)
    }
}

/// An owned `IDebugHostModule` reference with a borrowed `HostSymbol` base.
#[derive(Clone, Debug)]
pub struct HostModule(pub(crate) IDebugHostModule);

impl Deref for HostModule {
    type Target = HostSymbol;

    fn deref(&self) -> &Self::Target {
        HostSymbol::from_ref(&self.0)
    }
}

impl HostModule {
    /// Returns the module's image name, allowing a full path if requested.
    pub fn image_name(&self, allow_path: bool) -> windows_core::Result<String> {
        // SAFETY: live receiver; the flag is copied and windows-rs adopts the [out] BSTR.
        unsafe { self.0.GetImageName(u8::from(allow_path)) }.map(|name| name.to_string())
    }

    /// Returns the location where the module is loaded.
    pub fn base_location(&self) -> windows_core::Result<Location> {
        // SAFETY: live receiver; the result is a copied struct.
        unsafe { self.0.GetBaseLocation() }
    }

    /// Returns the file and product versions.
    pub fn version(&self) -> windows_core::Result<(u64, u64)> {
        let mut file_version = 0;
        let mut product_version = 0;
        // SAFETY: live receiver; both out pointers address writable scalars.
        unsafe {
            self.0
                .GetVersion(Some(&mut file_version), Some(&mut product_version))
        }?;
        Ok((file_version, product_version))
    }

    /// Finds a type in this module by name.
    pub fn find_type_by_name(&self, name: &U16CStr) -> windows_core::Result<HostType> {
        // SAFETY: live receiver; `name` is NUL-terminated and borrowed for the call, and windows-rs
        // adopts the AddRef'd [out] interface.
        unsafe { self.0.FindTypeByName(PCWSTR(name.as_ptr())) }.map(HostType)
    }

    /// Finds a global symbol in this module by name.
    pub fn find_symbol_by_name(&self, name: &U16CStr) -> windows_core::Result<HostSymbol> {
        // SAFETY: live receiver; `name` is NUL-terminated and borrowed for the call, and windows-rs
        // adopts the AddRef'd [out] interface.
        unsafe { self.0.FindSymbolByName(PCWSTR(name.as_ptr())) }.map(HostSymbol)
    }

    /// Finds the symbol at a relative virtual address in this module.
    pub fn find_symbol_by_rva(&self, rva: u64) -> windows_core::Result<HostSymbol> {
        // SAFETY: live receiver; `rva` is copied and windows-rs adopts the AddRef'd [out] symbol.
        unsafe { self.0.FindSymbolByRVA(rva) }.map(HostSymbol)
    }

    /// Returns the symbol containing `rva` and the offset of `rva` within it,
    /// or `None` if no symbol contains it.
    pub fn find_containing_symbol_by_rva(
        &self,
        rva: u64,
    ) -> windows_core::Result<Option<(HostSymbol, u64)>> {
        let module: IDebugHostModule2 = self.0.cast()?;
        let mut symbol = None;
        let mut offset = 0;
        // SAFETY: `module` is a live reference queried from the receiver; `rva` is copied, the
        // empty `symbol` slot takes the AddRef'd [out] interface, and `offset` is writable plain
        // data.
        match unsafe { module.FindContainingSymbolByRVA(rva, &mut symbol, &mut offset) } {
            // The host reports an address outside every symbol as E_FAIL.
            Err(error) if ModelErrorKind::from(error.code()) == ModelErrorKind::Failed => Ok(None),
            result => {
                result?;
                Ok(Some((HostSymbol(required(symbol)?), offset)))
            }
        }
    }
}

/// An owned `IDebugHostField` reference with a borrowed `HostSymbol` base.
#[derive(Clone, Debug)]
pub struct HostField(pub(crate) IDebugHostField);

impl Deref for HostField {
    type Target = HostSymbol;

    fn deref(&self) -> &Self::Target {
        HostSymbol::from_ref(&self.0)
    }
}

impl HostField {
    /// Returns how the field is stored.
    pub fn location_kind(&self) -> windows_core::Result<LocationKind> {
        // SAFETY: live receiver; the result is a copied enum.
        unsafe { self.0.GetLocationKind() }
    }

    /// Returns the field's offset within its containing type.
    pub fn offset(&self) -> windows_core::Result<u64> {
        // SAFETY: live receiver; the result is a copied scalar.
        unsafe { self.0.GetOffset() }
    }

    /// Returns the location of a static field.
    pub fn location(&self) -> windows_core::Result<Location> {
        // SAFETY: live receiver; the result is a copied struct.
        unsafe { self.0.GetLocation() }
    }

    /// Reads a constant field's value into an owned intrinsic.
    pub fn value(&self) -> windows_core::Result<Intrinsic> {
        // SAFETY: live receiver; the [out] VARIANT is returned by value.
        let value = unsafe { self.0.GetValue() }?;
        // SAFETY: the successful [out] VARIANT is initialized and owned by the caller.
        let value = unsafe { IntrinsicVariant::adopt(value) };
        Ok(value.into_intrinsic())
    }
}

/// An owned `IDebugHostConstant` reference with a borrowed `HostSymbol` base.
#[derive(Clone, Debug)]
pub struct HostConstant(pub(crate) IDebugHostConstant);

impl Deref for HostConstant {
    type Target = HostSymbol;

    fn deref(&self) -> &Self::Target {
        HostSymbol::from_ref(&self.0)
    }
}

impl HostConstant {
    /// Reads the constant's value into an owned intrinsic.
    pub fn value(&self) -> windows_core::Result<Intrinsic> {
        // SAFETY: live receiver; the [out] VARIANT is returned by value.
        let value = unsafe { self.0.GetValue() }?;
        // SAFETY: the successful [out] VARIANT is initialized and owned by the caller.
        let value = unsafe { IntrinsicVariant::adopt(value) };
        Ok(value.into_intrinsic())
    }
}

/// An owned `IDebugHostBaseClass` reference with a borrowed `HostSymbol` base.
#[derive(Clone, Debug)]
pub struct HostBaseClass(pub(crate) IDebugHostBaseClass);

impl Deref for HostBaseClass {
    type Target = HostSymbol;

    fn deref(&self) -> &Self::Target {
        HostSymbol::from_ref(&self.0)
    }
}

impl HostBaseClass {
    /// Returns the base class's offset within its derived type.
    pub fn offset(&self) -> windows_core::Result<u64> {
        // SAFETY: live receiver; the result is a copied scalar.
        unsafe { self.0.GetOffset() }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use windows::Win32::Foundation::{E_BOUNDS, E_NOTIMPL};
    use windows::Win32::System::Diagnostics::Debug::Extensions::{
        IDebugHostBaseClass_Impl, IDebugHostContext, IDebugHostSymbolEnumerator_Impl,
        IDebugHostSymbol_Impl, SymbolBaseClass,
    };
    use windows_core::{implement, ComObject, Ref, BSTR};

    use super::*;

    #[implement(IDebugHostBaseClass, Agile = false)]
    struct TestBaseClass;

    impl IDebugHostSymbol_Impl for TestBaseClass_Impl {
        fn GetContext(&self) -> windows_core::Result<IDebugHostContext> {
            Err(E_NOTIMPL.into())
        }

        fn EnumerateChildren(
            &self,
            _: SymbolKind,
            _: &PCWSTR,
        ) -> windows_core::Result<IDebugHostSymbolEnumerator> {
            Ok(ComObject::new(TestEnumerator(Cell::new(false))).into_interface())
        }

        fn GetSymbolKind(&self) -> windows_core::Result<SymbolKind> {
            Ok(SymbolBaseClass)
        }

        fn GetName(&self) -> windows_core::Result<BSTR> {
            Ok(BSTR::from("Base"))
        }

        fn GetType(&self) -> windows_core::Result<IDebugHostType> {
            Err(E_NOTIMPL.into())
        }

        fn GetContainingModule(&self) -> windows_core::Result<IDebugHostModule> {
            Err(E_NOTIMPL.into())
        }

        fn CompareAgainst(&self, _: Ref<IDebugHostSymbol>, _: u32) -> windows_core::Result<bool> {
            Err(E_NOTIMPL.into())
        }
    }

    impl IDebugHostBaseClass_Impl for TestBaseClass_Impl {
        fn GetOffset(&self) -> windows_core::Result<u64> {
            Ok(16)
        }
    }

    #[implement(IDebugHostSymbolEnumerator, Agile = false)]
    struct TestEnumerator(Cell<bool>);

    impl IDebugHostSymbolEnumerator_Impl for TestEnumerator_Impl {
        fn Reset(&self) -> windows_core::Result<()> {
            self.0.set(false);
            Ok(())
        }

        fn GetNext(&self) -> windows_core::Result<IDebugHostSymbol> {
            if self.0.replace(true) {
                return Err(E_BOUNDS.into());
            }
            let base: IDebugHostBaseClass = ComObject::new(TestBaseClass).into_interface();
            base.cast()
        }
    }

    #[test]
    fn enumerated_symbols_can_be_queried_for_their_derived_interface() {
        let parent = HostBaseClass(ComObject::new(TestBaseClass).into_interface());
        let children = parent.enumerate_children(SymbolBaseClass, None).unwrap();
        let symbol = children.get_next().unwrap().unwrap();
        let base = symbol.as_base_class().unwrap();
        drop(symbol);

        assert_eq!(base.symbol_kind().unwrap(), SymbolBaseClass);
        assert_eq!(base.name().unwrap(), "Base");
        assert_eq!(base.offset().unwrap(), 16);
        assert!(children.get_next().unwrap().is_none());
        children.reset().unwrap();
        assert!(children.get_next().unwrap().is_some());
    }
}
