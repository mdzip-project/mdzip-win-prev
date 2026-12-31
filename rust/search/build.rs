// The same as the previews' build.rs, which explains it, with fewer DLLs.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu") {
        return;
    }
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
    let target = std::env::var("TARGET").unwrap_or_default();
    if let Ok(out) = std::process::Command::new(rustc).args(["--print", "sysroot"]).output() {
        let sysroot = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        println!("cargo:rustc-link-search=native={sysroot}\\lib\\rustlib\\{target}\\lib\\self-contained");
    }
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    println!("cargo:rustc-link-search=native={root}\\System32");

    // As trailing linker arguments: GNU ld reads each library once, where it
    // stands, and these must come after every crate that calls into them.
    for lib in ["kernel32", "user32", "gdi32", "advapi32", "ole32", "oleaut32", "shell32", "rpcrt4"] {
        println!("cargo:rustc-link-arg=-l{lib}");
    }
    // No MinGW import library ships with Rust for these; ld reads the DLL.
    for dll in ["combase.dll", "shlwapi.dll", "propsys.dll"] {
        println!("cargo:rustc-link-arg=-l:{dll}");
    }
    // ld takes a function that one of these DLLs only forwards to another DLL
    // for data, and patches the call when the program starts; that aborts the
    // process when the two are loaded more than 2 GB apart. This makes it a
    // link error ("undefined reference") instead: name the other DLL above.
    println!("cargo:rustc-link-arg=-Wl,--disable-auto-import");
}
