#![doc = include_str!("../readme.md")]
#![no_std]

// MDZip preview handler: a copy of windows-link 0.2.1 that differs only on the
// windows-gnu target. Upstream always imports with `raw-dylib`, which rustc
// turns into import libraries with `dlltool`, and dlltool needs a GNU
// assembler that Rust's own MinGW toolchain doesn't ship. On windows-gnu this
// declares the function with no library at all, and the preview handler's
// build script names the libraries it uses (MinGW's import libraries, or a
// DLL in System32 that GNU ld reads directly). On MSVC it is upstream's code,
// unchanged. See rust/README.md.

/// Defines an external function to import.
#[cfg(all(windows, target_env = "gnu"))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

/// Defines an external function to import.
#[cfg(all(windows, not(target_env = "gnu"), target_arch = "x86"))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim", import_name_type = "undecorated")]
        extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

/// Defines an external function to import.
#[cfg(all(windows, not(target_env = "gnu"), not(target_arch = "x86")))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim")]
        extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}

/// Defines an external function to import.
#[cfg(not(windows))]
#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        extern $abi {
            pub fn $($function)*;
        }
    )
}
