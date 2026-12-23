fn main() {
    println!("cargo:rerun-if-env-changed=INDEEV_OTA_REPO");
    println!("cargo:rerun-if-changed=../.git/config");
    let repo = std::env::var("INDEEV_OTA_REPO")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            let salida = std::process::Command::new("git")
                .args(["remote", "get-url", "origin"])
                .output()
                .ok()?;
            repo_de_url(String::from_utf8_lossy(&salida.stdout).trim())
        });
    if let Some(r) = repo {
        println!("cargo:rustc-env=INDEEV_OTA_REPO={r}");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        voz_macos();
    }
    tauri_build::build()
}

fn repo_de_url(url: &str) -> Option<String> {
    let resto = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("git@github.com:"))?;
    let resto = resto.trim_end_matches('/').trim_end_matches(".git");
    let mut partes = resto.split('/');
    let (dueno, repo) = (partes.next()?, partes.next()?);
    let valido = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    (partes.next().is_none() && valido(dueno) && valido(repo)).then(|| format!("{dueno}/{repo}"))
}

fn voz_macos() {
    use std::{env, path::PathBuf, process::Command};

    for fuente in ["voz-nativa/Microfono.swift", "voz-nativa/Apple.swift", "voz-nativa/Archivo.swift"] {
        println!("cargo:rerun-if-changed={fuente}");
    }
    println!("cargo:rerun-if-changed=voz-nativa/Anillo.c");
    println!("cargo:rerun-if-changed=voz-nativa/Anillo.h");
    println!("cargo:rerun-if-env-changed=INDEEV_VOZ_SIN_SPEECH");
    println!("cargo:rustc-check-cfg=cfg(voz_sin_speech)");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        _ => panic!("arquitectura macOS no admitida"),
    };
    let swift = xcrun(&["--find", "swiftc"]);
    let sdk = xcrun(&["--show-sdk-path"]);
    let sin_speech = env::var("INDEEV_VOZ_SIN_SPEECH").as_deref() == Ok("1");
    let objetivo = format!("{arch}-apple-macosx13.0");
    let anillo = out.join("voz-anillo.o");
    let cc = Command::new("xcrun")
        .args([
            "clang",
            "-target",
            &objetivo,
            "-isysroot",
            &sdk,
            "-std=c11",
            "-O2",
        ])
        .args(["-c", "voz-nativa/Anillo.c", "-o"])
        .arg(&anillo)
        .status()
        .expect("compilar anillo de PCM");
    assert!(cc.success(), "falló el anillo de PCM");
    let mut construir = Command::new(&swift);
    construir
        .args(["-target", &objetivo, "-sdk", &sdk])
        .args(["-import-objc-header", "voz-nativa/Anillo.h"])
        .args(["-O", "-parse-as-library", "-emit-library", "-static"])
        .args(["voz-nativa/Microfono.swift", "voz-nativa/Apple.swift", "voz-nativa/Archivo.swift"])
        .arg(&anillo)
        .arg("-o")
        .arg(out.join("libvoz_nativa.a"));
    if sin_speech {
        construir.args(["-D", "VOZ_SIN_SPEECH"]);
        println!("cargo:rustc-cfg=voz_sin_speech");
    }
    assert!(
        construir.status().expect("ejecutar swiftc").success(),
        "falló el adaptador nativo de voz"
    );
    let swift_lib = PathBuf::from(swift)
        .parent()
        .unwrap()
        .join("../lib/swift/macosx");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-search=native={}", swift_lib.display());
    println!("cargo:rustc-link-search=native={sdk}/usr/lib/swift");
    println!("cargo:rustc-link-lib=static=voz_nativa");
    for framework in ["AVFoundation", "Foundation", "CoreMedia"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    if !sin_speech
        && PathBuf::from(&sdk)
            .join("System/Library/Frameworks/Speech.framework")
            .is_dir()
    {
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,Speech");
    }
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    if env::var_os("CARGO_FEATURE_VOZ_Q5").is_some() {
        let runtime = xcrun(&["--sdk", "macosx", "clang", "-print-file-name=libclang_rt.osx.a"]);
        assert!(PathBuf::from(&runtime).is_file(), "Falta compiler-rt de macOS para Q5");
        println!("cargo:rustc-link-arg={runtime}");
    }
}

fn xcrun(args: &[&str]) -> String {
    let salida = std::process::Command::new("xcrun")
        .args(args)
        .output()
        .expect("ejecutar xcrun");
    assert!(salida.status.success(), "falló xcrun");
    String::from_utf8(salida.stdout)
        .expect("ruta del SDK")
        .trim()
        .to_owned()
}
