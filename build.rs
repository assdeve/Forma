fn main() {
    println!("cargo:rerun-if-changed=Forma.ico");
    println!("cargo:rerun-if-changed=Forma.rc");
    let res = std::env::var("OUT_DIR").unwrap() + "\\Forma.res";
    assert!(std::process::Command::new("rc.exe")
        .args(["/nologo", "/fo", &res, "Forma.rc"])
        .status()
        .unwrap()
        .success());
    println!("cargo:rustc-link-arg={res}");
}
