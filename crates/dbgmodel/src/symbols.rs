//! Debug symbols: modules, types, fields, constants and base classes.
//!
//! These handles query the debugger's symbol information, which never runs
//! extension code, so their methods take no [`Host`] token. The exceptions
//! are [`Field::value`] and [`Constant::value`], which box their value as an
//! [`Object`].

use dbgmodel_sys::host::HostTypeSignature;
use dbgmodel_sys::symbols::{
    HostBaseClass, HostConstant, HostField, HostModule, HostSymbol, HostSymbols, HostType,
};

use crate::error::wide;
use crate::{
    ArrayDimension, CallingConventionKind, Error, Host, HostContext, Intrinsic, IntrinsicKind,
    LanguageKind, Location, LocationKind, Object, PointerKind, SymbolKind, TypeKind, VarArgsKind,
    VariantType,
};

/// Converts a failed host call into an [`Error`] that names the API.
fn failed(api: &'static str) -> impl FnOnce(windows_core::Error) -> Error {
    move |error| Error::from_windows(api, error)
}

/// Declares a cloneable handle around a sys symbol type.
macro_rules! handle {
    ($(#[$meta:meta])* $name:ident($sys:ty)) => {
        $(#[$meta])*
        #[derive(Clone)]
        pub struct $name($sys);

        impl $name {
            #[cfg_attr(not(feature = "unchecked"), allow(dead_code))]
            pub(crate) fn as_sys(&self) -> &$sys {
                &self.0
            }

            #[cfg_attr(not(feature = "unchecked"), allow(dead_code))]
            pub(crate) fn from_sys(value: $sys) -> Self {
                Self(value)
            }
        }
    };
}

/// Declares methods that call the sys method of the same purpose, optionally
/// convert the result, and name the host API in any error.
macro_rules! forward {
    ($(
        $(#[$meta:meta])*
        fn $name:ident($($arg:ident: $ty:ty),*) -> $out:ty
            = $sys:ident($($sys_arg:expr),*) $(=> $map:expr)?, $api:literal;
    )*) => {
        $(
            $(#[$meta])*
            pub fn $name(&self $(, $arg: $ty)*) -> Result<$out, Error> {
                self.0
                    .$sys($($sys_arg),*)
                    $(.map($map))?
                    .map_err(failed(concat!($api, " failed")))
            }
        )*
    };
}

handle! {
    /// A debug symbol of any kind.
    Symbol(HostSymbol)
}

impl Symbol {
    forward! {
        /// Returns the symbol's name.
        fn name() -> String = name(), "IDebugHostSymbol::GetName";
        /// Returns the kind of symbol.
        fn kind() -> SymbolKind = symbol_kind() => SymbolKind::from_raw,
            "IDebugHostSymbol::GetSymbolKind";
        /// Returns the host context the symbol belongs to.
        fn context() -> HostContext = context() => HostContext::from_sys,
            "IDebugHostSymbol::GetContext";
        /// Returns the symbol's type, such as a field's or function's type.
        fn type_info() -> Type = type_info() => Type, "IDebugHostSymbol::GetType";
        /// Returns the module that contains the symbol.
        fn containing_module() -> Module = containing_module() => Module,
            "IDebugHostSymbol::GetContainingModule";
        /// Returns the source language of the symbol.
        fn language() -> LanguageKind = language() => LanguageKind::from_raw,
            "IDebugHostSymbol2::GetLanguage";
        /// Views the symbol as a type, failing if it is not one.
        fn as_type() -> Type = as_type() => Type, "QueryInterface(IDebugHostType)";
        /// Views the symbol as a module, failing if it is not one.
        fn as_module() -> Module = as_module() => Module, "QueryInterface(IDebugHostModule)";
        /// Views the symbol as a field, failing if it is not one.
        fn as_field() -> Field = as_field() => Field, "QueryInterface(IDebugHostField)";
        /// Views the symbol as a constant, failing if it is not one.
        fn as_constant() -> Constant = as_constant() => Constant,
            "QueryInterface(IDebugHostConstant)";
        /// Views the symbol as a base class, failing if it is not one.
        fn as_base_class() -> BaseClass = as_base_class() => BaseClass,
            "QueryInterface(IDebugHostBaseClass)";
        /// Returns whether `other` is the same symbol.
        fn compare(other: &Symbol) -> bool = compare_against(&other.0, 0),
            "IDebugHostSymbol::CompareAgainst";
    }

    /// Enumerates the symbol's children of every kind.
    pub fn children(&self) -> Result<SymbolChildren, Error> {
        self.enumerate_children(SymbolKind::Any, None)
    }

    /// Enumerates the symbol's children of one kind.
    pub fn children_of_kind(&self, kind: SymbolKind) -> Result<SymbolChildren, Error> {
        self.enumerate_children(kind, None)
    }

    /// Enumerates the symbol's children of one kind with the given name.
    pub fn children_named(&self, kind: SymbolKind, name: &str) -> Result<SymbolChildren, Error> {
        self.enumerate_children(kind, Some(name))
    }

    fn enumerate_children(
        &self,
        kind: SymbolKind,
        name: Option<&str>,
    ) -> Result<SymbolChildren, Error> {
        let name = name.map(wide).transpose()?;
        self.0
            .enumerate_children(kind.to_raw(), name.as_deref())
            .map(|children| SymbolChildren(children.into_iter()))
            .map_err(failed("IDebugHostSymbol::EnumerateChildren failed"))
    }
}

/// An iterator over a symbol's children. It ends after the first error.
pub struct SymbolChildren(HostSymbols);

impl Iterator for SymbolChildren {
    type Item = Result<Symbol, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|symbol| {
            symbol
                .map(Symbol)
                .map_err(failed("IDebugHostSymbolEnumerator::GetNext failed"))
        })
    }
}

impl std::iter::FusedIterator for SymbolChildren {}

handle! {
    /// A module (an image loaded in the target) and its symbols.
    Module(HostModule)
}

impl Module {
    forward! {
        /// Returns the module's image name, with its full path if `allow_path` is set.
        fn image_name(allow_path: bool) -> String = image_name(allow_path),
            "IDebugHostModule::GetImageName";
        /// Returns the location where the module is loaded.
        fn base_location() -> Location = base_location() => Location::from_raw,
            "IDebugHostModule::GetBaseLocation";
        /// Returns the module's file and product versions.
        fn version() -> (u64, u64) = version(), "IDebugHostModule::GetVersion";
        /// Returns the symbol at a relative virtual address in the module.
        fn find_symbol_by_rva(rva: u64) -> Symbol = find_symbol_by_rva(rva) => Symbol,
            "IDebugHostModule::FindSymbolByRVA";
        /// Returns the symbol containing a relative virtual address and the
        /// offset of the address within it, or `None` if no symbol contains it.
        fn find_containing_symbol_by_rva(rva: u64) -> Option<(Symbol, u64)>
            = find_containing_symbol_by_rva(rva)
                => |found| found.map(|(symbol, offset)| (Symbol(symbol), offset)),
            "IDebugHostModule2::FindContainingSymbolByRVA";
    }

    /// Returns the module as a generic symbol.
    pub fn as_symbol(&self) -> Symbol {
        Symbol((*self.0).clone())
    }

    /// Finds a type in the module by name.
    pub fn find_type(&self, name: &str) -> Result<Type, Error> {
        self.0
            .find_type_by_name(&wide(name)?)
            .map(Type)
            .map_err(failed("IDebugHostModule::FindTypeByName failed"))
    }

    /// Finds a global symbol in the module by name.
    pub fn find_symbol(&self, name: &str) -> Result<Symbol, Error> {
        self.0
            .find_symbol_by_name(&wide(name)?)
            .map(Symbol)
            .map_err(failed("IDebugHostModule::FindSymbolByName failed"))
    }
}

handle! {
    /// A pattern that matches native type names, used to attach models to types.
    TypeSignature(HostTypeSignature)
}

handle! {
    /// A native type.
    Type(HostType)
}

impl Type {
    forward! {
        /// Returns the type's name.
        fn name() -> String = name(), "IDebugHostSymbol::GetName";
        /// Returns the kind of type.
        fn kind() -> TypeKind = type_kind() => TypeKind::from_raw, "IDebugHostType::GetTypeKind";
        /// Returns the size of the type in bytes.
        fn size() -> u64 = size(), "IDebugHostType::GetSize";
        /// Returns the type a pointer or array type is built from.
        fn base_type() -> Self = base_type() => Self, "IDebugHostType::GetBaseType";
        /// Returns the class a pointer-to-member type points into.
        fn member_type() -> Self = member_type() => Self, "IDebugHostType::GetMemberType";
        /// Returns the kind of a pointer type.
        fn pointer_kind() -> PointerKind = pointer_kind() => PointerKind::from_raw,
            "IDebugHostType::GetPointerKind";
        /// Returns a pointer type of the given kind to this type.
        fn pointer_to(kind: PointerKind) -> Self = pointer_to(kind.to_raw()) => Self,
            "IDebugHostType::CreatePointerTo";
        /// Returns a hash of the type.
        fn hash_code() -> u32 = hash_code(), "IDebugHostType::GetHashCode";
        /// Returns whether the type is a typedef.
        fn is_typedef() -> bool = is_typedef(), "IDebugHostType2::IsTypedef";
        /// Returns the type a typedef names directly.
        fn typedef_base_type() -> Self = typedef_base_type() => Self,
            "IDebugHostType2::GetTypedefBaseType";
        /// Returns the type a chain of typedefs finally names.
        fn typedef_final_base_type() -> Self = typedef_final_base_type() => Self,
            "IDebugHostType2::GetTypedefFinalBaseType";
        /// Returns the dimensions of an array type.
        fn array_dimensions() -> Vec<ArrayDimension> = array_dimensions()
            => |dimensions| dimensions.into_iter().map(ArrayDimension::from_raw).collect(),
            "IDebugHostType::GetArrayDimensions";
        /// Returns a function type's calling convention.
        fn function_calling_convention() -> CallingConventionKind
            = function_calling_convention() => CallingConventionKind::from_raw,
            "IDebugHostType::GetFunctionCallingConvention";
        /// Returns a function type's return type.
        fn function_return_type() -> Self = function_return_type() => Self,
            "IDebugHostType::GetFunctionReturnType";
        /// Returns the `this` pointer type of a member function type.
        fn function_instance_pointer_type() -> Self = function_instance_pointer_type() => Self,
            "IDebugHostType2::GetFunctionInstancePointerType";
        /// Returns whether a function type takes variable arguments, and how.
        fn function_varargs_kind() -> VarArgsKind
            = function_varargs_kind() => VarArgsKind::from_raw,
            "IDebugHostType2::GetFunctionVarArgsKind";
        /// Returns a function type's parameter types.
        fn function_parameter_types() -> Vec<Self> = function_parameter_types()
            => |types| types.into_iter().map(Self).collect(),
            "IDebugHostType::GetFunctionParameterTypeAt";
        /// Returns whether the type is a template instantiation.
        fn is_generic() -> bool = is_generic(), "IDebugHostType::IsGeneric";
        /// Returns a template instantiation's arguments.
        fn generic_arguments() -> Vec<Symbol> = generic_arguments()
            => |symbols| symbols.into_iter().map(Symbol).collect(),
            "IDebugHostType::GetGenericArgumentAt";
        /// Returns an intrinsic type's kind and its VARIANT type tag.
        /// For the size in bytes, use [`size`](Self::size).
        fn intrinsic() -> (IntrinsicKind, VariantType) = intrinsic_type()
            => |(kind, variant_type)| (IntrinsicKind::from_raw(kind), variant_type),
            "IDebugHostType::GetIntrinsicType";
        /// Returns a bit field's least significant bit and length in bits.
        fn bit_field() -> (u32, u32) = bit_field(), "IDebugHostType::GetBitField";
    }

    /// Returns the type as a generic symbol.
    pub fn as_symbol(&self) -> Symbol {
        Symbol((*self.0).clone())
    }

    /// Returns whether the type is an intrinsic type such as `int`.
    pub fn is_intrinsic(&self) -> Result<bool, Error> {
        Ok(self.kind()? == TypeKind::Intrinsic)
    }

    /// Returns whether the type is a pointer or pointer-to-member type.
    pub fn is_pointer(&self) -> Result<bool, Error> {
        Ok(matches!(
            self.kind()?,
            TypeKind::Pointer | TypeKind::MemberPointer
        ))
    }

    /// Returns whether the type is an array type.
    pub fn is_array(&self) -> Result<bool, Error> {
        Ok(self.kind()? == TypeKind::Array)
    }

    /// Returns whether the type is a function type.
    pub fn is_function(&self) -> Result<bool, Error> {
        Ok(self.kind()? == TypeKind::Function)
    }

    /// Returns whether a function type takes variable arguments.
    pub fn is_varargs(&self) -> Result<bool, Error> {
        Ok(self.function_varargs_kind()? != VarArgsKind::None)
    }

    /// Returns an array type with the given dimensions whose elements are this type.
    pub fn create_array_of(&self, dimensions: &[ArrayDimension]) -> Result<Self, Error> {
        let dimensions = dimensions
            .iter()
            .map(|dimension| dimension.to_raw())
            .collect::<Vec<_>>();
        self.0
            .array_of(&dimensions)
            .map(Self)
            .map_err(failed("IDebugHostType::CreateArrayOf failed"))
    }

    /// Enumerates the type's fields.
    pub fn fields(&self) -> Result<SymbolChildren, Error> {
        self.as_symbol().children_of_kind(SymbolKind::Field)
    }

    /// Enumerates the type's base classes.
    pub fn base_classes(&self) -> Result<SymbolChildren, Error> {
        self.as_symbol().children_of_kind(SymbolKind::BaseClass)
    }
}

handle! {
    /// A constant symbol, such as a non-type template argument.
    Constant(HostConstant)
}

impl Constant {
    /// Returns the constant as a generic symbol.
    pub fn as_symbol(&self) -> Symbol {
        Symbol((*self.0).clone())
    }

    /// Returns the constant's value boxed as an object.
    pub fn value(&self, host: &Host) -> Result<Object, Error> {
        let value = self
            .0
            .value()
            .map_err(failed("IDebugHostConstant::GetValue failed"))?;
        host.box_value(&Intrinsic::from_sys(value))
    }
}

handle! {
    /// A base class of a type.
    BaseClass(HostBaseClass)
}

impl BaseClass {
    forward! {
        /// Returns the offset of the base class within the derived type.
        fn offset() -> u64 = offset(), "IDebugHostBaseClass::GetOffset";
    }

    /// Returns the base class as a generic symbol.
    pub fn as_symbol(&self) -> Symbol {
        Symbol((*self.0).clone())
    }
}

handle! {
    /// A data member of a type.
    Field(HostField)
}

impl Field {
    forward! {
        /// Returns the field's name.
        fn name() -> String = name(), "IDebugHostSymbol::GetName";
        /// Returns the field's type.
        fn type_info() -> Type = type_info() => Type, "IDebugHostSymbol::GetType";
        /// Returns the offset of an instance member within its type.
        fn offset() -> u64 = offset(), "IDebugHostField::GetOffset";
        /// Returns the location of a static member.
        fn location() -> Location = location() => Location::from_raw,
            "IDebugHostField::GetLocation";
        /// Returns where the field is stored.
        fn location_kind() -> LocationKind = location_kind() => LocationKind::from_raw,
            "IDebugHostField::GetLocationKind";
    }

    /// Returns the field as a generic symbol.
    pub fn as_symbol(&self) -> Symbol {
        Symbol((*self.0).clone())
    }

    /// Returns whether the field is an instance member.
    pub fn is_member(&self) -> Result<bool, Error> {
        Ok(self.location_kind()? == LocationKind::Member)
    }

    /// Returns whether the field is a static member.
    pub fn is_static(&self) -> Result<bool, Error> {
        Ok(self.location_kind()? == LocationKind::Static)
    }

    /// Returns whether the field is a constant.
    pub fn is_constant(&self) -> Result<bool, Error> {
        Ok(self.location_kind()? == LocationKind::Constant)
    }

    /// Returns a constant field's value boxed as an object.
    pub fn value(&self, host: &Host) -> Result<Object, Error> {
        let value = self
            .0
            .value()
            .map_err(failed("IDebugHostField::GetValue failed"))?;
        host.box_value(&Intrinsic::from_sys(value))
    }
}
