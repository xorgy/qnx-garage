use std::path::PathBuf;
use std::process::Command;

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=shaders");
    for entry in std::fs::read_dir("shaders").unwrap() {
        let path = entry.unwrap().path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "vert" | "frag" | "comp") {
            continue;
        }
        let name = path.file_name().unwrap().to_str().unwrap();
        let status = Command::new("glslc")
            .args(["--target-env=vulkan1.3", "-O", "-Werror"])
            .arg(&path)
            .arg("-o")
            .arg(out.join(format!("{name}.spv")))
            .status()
            .expect("run glslc (install shaderc)");
        assert!(status.success(), "glslc failed on {name}");
    }
}
