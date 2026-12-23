//! Plain Rust value types for DbgModel enumerations and structures.
//!
//! These mirror the raw DbgModel/DbgEng types so the high-level API does not
//! expose the raw bindings. Enumerations are `#[non_exhaustive]` and carry an
//! `Other` variant for values this crate does not name.

use windows::Win32::System::Diagnostics::Debug::Extensions as raw;

macro_rules! raw_enum {
    (
        $(#[$meta:meta])*
        $name:ident: $raw:ident {
            $($(#[$variant_meta:meta])* $variant:ident = $constant:ident,)*
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name {
            $($(#[$variant_meta])* $variant,)*
            /// A value this crate does not name.
            Other(i32),
        }

        impl $name {
            #[allow(dead_code)]
            pub(crate) fn from_raw(value: raw::$raw) -> Self {
                $(if value == raw::$constant {
                    return Self::$variant;
                })*
                Self::Other(value.0)
            }

            #[allow(dead_code)]
            pub(crate) fn to_raw(self) -> raw::$raw {
                match self {
                    $(Self::$variant => raw::$constant,)*
                    Self::Other(value) => raw::$raw(value),
                }
            }
        }
    };
}

raw_enum! {
    /// DbgModel's preferred display format for a value.
    PreferredFormat: PreferredFormat {
        None = FormatNone,
        SingleCharacter = FormatSingleCharacter,
        QuotedString = FormatQuotedString,
        String = FormatString,
        QuotedUnicodeString = FormatQuotedUnicodeString,
        UnicodeString = FormatUnicodeString,
        QuotedUtf8String = FormatQuotedUTF8String,
        Utf8String = FormatUTF8String,
        BstrString = FormatBSTRString,
        QuotedHString = FormatQuotedHString,
        HString = FormatHString,
        Raw = FormatRaw,
        EnumNameOnly = FormatEnumNameOnly,
        EscapedStringWithQuote = FormatEscapedStringWithQuote,
        Utf32String = FormatUTF32String,
        QuotedUtf32String = FormatQuotedUTF32String,
    }
}

impl crate::UnboxObject for PreferredFormat {
    fn unbox_object(object: &crate::Object) -> Result<Self, crate::Error> {
        Ok(Self::from_raw(raw::PreferredFormat(object.unbox()?)))
    }
}

raw_enum! {
    /// The kind of a DbgModel object.
    ObjectKind: ModelObjectKind {
        /// A property accessor.
        PropertyAccessor = ObjectPropertyAccessor,
        /// A debugger host context.
        Context = ObjectContext,
        /// A typed object in the target.
        TargetObject = ObjectTargetObject,
        /// A reference to a typed object in the target.
        TargetObjectReference = ObjectTargetObjectReference,
        /// A synthetic object.
        Synthetic = ObjectSynthetic,
        /// No value.
        NoValue = ObjectNoValue,
        /// An error.
        Error = ObjectError,
        /// An intrinsic (scalar or string) value.
        Intrinsic = ObjectIntrinsic,
        /// A method.
        Method = ObjectMethod,
        /// A reference to a key.
        KeyReference = ObjectKeyReference,
    }
}

raw_enum! {
    /// The kind of a debug symbol.
    SymbolKind: SymbolKind {
        /// Any symbol; used to enumerate children of every kind.
        Any = Symbol,
        /// A module.
        Module = SymbolModule,
        /// A type.
        Type = SymbolType,
        /// A field of a type.
        Field = SymbolField,
        /// A constant.
        Constant = SymbolConstant,
        /// Data.
        Data = SymbolData,
        /// A base class.
        BaseClass = SymbolBaseClass,
        /// A public symbol.
        Public = SymbolPublic,
        /// A function.
        Function = SymbolFunction,
    }
}

raw_enum! {
    /// The kind of a native type.
    TypeKind: TypeKind {
        /// A user-defined type (struct, class or union).
        Udt = TypeUDT,
        /// A pointer.
        Pointer = TypePointer,
        /// A pointer to member.
        MemberPointer = TypeMemberPointer,
        /// An array.
        Array = TypeArray,
        /// A function.
        Function = TypeFunction,
        /// A typedef.
        Typedef = TypeTypedef,
        /// An enumeration.
        Enum = TypeEnum,
        /// An intrinsic type.
        Intrinsic = TypeIntrinsic,
        /// An extended array.
        ExtendedArray = TypeExtendedArray,
    }
}

raw_enum! {
    /// The kind of a pointer type.
    PointerKind: PointerKind {
        /// `T*`.
        Standard = PointerStandard,
        /// `T&`.
        Reference = PointerReference,
        /// `T&&`.
        RValueReference = PointerRValueReference,
        /// `T^`.
        CxHat = PointerCXHat,
        /// A managed reference.
        ManagedReference = PointerManagedReference,
    }
}

raw_enum! {
    /// Where a field is stored.
    LocationKind: LocationKind {
        /// An instance member.
        Member = LocationMember,
        /// A static member.
        Static = LocationStatic,
        /// A constant value.
        Constant = LocationConstant,
        /// No location.
        None = LocationNone,
    }
}

raw_enum! {
    /// The source language of a symbol.
    LanguageKind: LanguageKind {
        /// Unknown.
        Unknown = LanguageUnknown,
        /// C.
        C = LanguageC,
        /// C++.
        Cpp = LanguageCPP,
        /// Assembly.
        Assembly = LanguageAssembly,
    }
}

raw_enum! {
    /// A function's calling convention.
    CallingConventionKind: CallingConventionKind {
        /// Unknown.
        Unknown = CallingConventionUnknown,
        /// `__cdecl`.
        CDecl = CallingConventionCDecl,
        /// `__fastcall`.
        FastCall = CallingConventionFastCall,
        /// `__stdcall`.
        StdCall = CallingConventionStdCall,
        /// `__syscall`.
        SysCall = CallingConventionSysCall,
        /// `__thiscall`.
        ThisCall = CallingConventionThisCall,
    }
}

raw_enum! {
    /// Whether a function takes variable arguments.
    VarArgsKind: VarArgsKind {
        /// No variable arguments.
        None = VarArgsNone,
        /// C-style `...`.
        CStyle = VarArgsCStyle,
    }
}

raw_enum! {
    /// The kind of an intrinsic native type.
    IntrinsicKind: IntrinsicKind {
        /// `void`.
        Void = IntrinsicVoid,
        /// `bool`.
        Bool = IntrinsicBool,
        /// `char`.
        Char = IntrinsicChar,
        /// `wchar_t`.
        WChar = IntrinsicWChar,
        /// A signed integer.
        Int = IntrinsicInt,
        /// An unsigned integer.
        UInt = IntrinsicUInt,
        /// A signed long integer.
        Long = IntrinsicLong,
        /// An unsigned long integer.
        ULong = IntrinsicULong,
        /// A floating-point number.
        Float = IntrinsicFloat,
        /// `HRESULT`.
        HResult = IntrinsicHRESULT,
        /// `char16_t`.
        Char16 = IntrinsicChar16,
        /// `char32_t`.
        Char32 = IntrinsicChar32,
    }
}

/// A location in the target's address spaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Location {
    /// Host-defined address-space information; zero for virtual memory.
    pub host_defined: u64,
    /// The offset within the address space.
    pub offset: u64,
}

impl Location {
    /// A location in the target's virtual address space.
    pub const fn virtual_address(offset: u64) -> Self {
        Self {
            host_defined: 0,
            offset,
        }
    }

    pub(crate) fn from_raw(location: raw::Location) -> Self {
        Self {
            host_defined: location.HostDefined,
            offset: location.Offset,
        }
    }

    pub(crate) fn to_raw(self) -> raw::Location {
        raw::Location {
            HostDefined: self.host_defined,
            Offset: self.offset,
        }
    }
}

/// One dimension of an array type.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ArrayDimension {
    /// The index of the first element.
    pub lower_bound: i64,
    /// The number of elements.
    pub length: u64,
    /// The distance in bytes between elements.
    pub stride: u64,
}

impl ArrayDimension {
    pub(crate) fn from_raw(dimension: raw::ArrayDimension) -> Self {
        Self {
            lower_bound: dimension.LowerBound,
            length: dimension.Length,
            stride: dimension.Stride,
        }
    }

    pub(crate) fn to_raw(self) -> raw::ArrayDimension {
        raw::ArrayDimension {
            LowerBound: self.lower_bound,
            Length: self.length,
            Stride: self.stride,
        }
    }
}

/// Options for raw (native) value lookups.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RawSearchFlags {
    no_bases: bool,
}

impl RawSearchFlags {
    /// Search the type and its base classes.
    pub const NONE: Self = Self { no_bases: false };
    /// Do not search base classes.
    pub const NO_BASES: Self = Self { no_bases: true };

    pub(crate) fn to_raw(self) -> raw::RawSearchFlags {
        if self.no_bases {
            raw::RawSearchNoBases
        } else {
            raw::RawSearchNone
        }
    }
}
