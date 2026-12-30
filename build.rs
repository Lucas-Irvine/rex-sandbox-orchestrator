fn main() {
    println!("cargo:rerun-if-env-changed=RBOX_LINUX_RUNNER");
    let dest = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("runner");
    if let Some(path) = std::env::var_os("RBOX_LINUX_RUNNER") {
        let path = std::fs::canonicalize(path).expect("missing Linux runner");
        println!("cargo:rerun-if-changed={}", path.display());
        let data = std::fs::read(path).unwrap();
        assert!(
            data.starts_with(b"\x7fELF\x02\x01") && data.get(18..20) == Some(&[62, 0][..]),
            "expected Linux amd64 worker"
        );
        std::fs::write(dest, data).unwrap();
    } else {
        std::fs::write(dest, []).unwrap();
    }
}
