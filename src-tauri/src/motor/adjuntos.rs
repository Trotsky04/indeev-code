//! Adjuntos del redactor: conserva la ruta estable del archivo y copia sólo lo efímero.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Serialize;
use std::ffi::CStr;
use std::fs::{self, File};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const MAX_COPIA: u64 = 512 * 1024 * 1024;
const RETENCION: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const ABRIR_DIRECTORIO: libc::c_int = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
const EXT_IMAGEN: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "heic", "avif", "bmp"];

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Preparado {
    pub ruta: String,
    pub original: String,
    pub nombre: String,
    pub efimera: bool,
    pub imagen: bool,
    pub carpeta: bool,
}

pub fn es_imagen(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| EXT_IMAGEN.contains(&e.to_ascii_lowercase().as_str()))
}

pub fn es_efimera(p: &Path, home: &Path) -> bool {
    let fijas = ["/tmp/", "/private/tmp/", "/var/folders/", "/private/var/folders/", "/private/var/tmp/", "/var/tmp/"];
    let s = p.to_string_lossy();
    if fijas.iter().any(|f| s.starts_with(f)) {
        return true;
    }
    ["Library/Caches", "Library/Containers", "Library/Group Containers", ".Trash"]
        .iter()
        .any(|r| p.starts_with(home.join(r)))
}

fn carpeta_del_dia(base: &Path) -> Result<PathBuf, String> {
    let dia = chrono_dia();
    let d = base.join(dia);
    fs::create_dir_all(&d).map_err(|e| format!("No se pudo crear la carpeta de adjuntos: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for c in [base, d.as_path()] {
            let _ = fs::set_permissions(c, fs::Permissions::from_mode(0o700));
        }
    }
    Ok(d)
}

fn purgar(base: &Path, ahora: SystemTime) {
    let Some(limite) = ahora.checked_sub(RETENCION)
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()) else { return };
    let Ok(dir) = fs::OpenOptions::new().read(true).custom_flags(ABRIR_DIRECTORIO).open(base) else { return };

    if dir.lock().is_ok() {
        purgar_directorio(dir, (limite.as_secs() as i64, limite.subsec_nanos() as i64), true);
    }
}

fn purgar_directorio(dir: File, limite: (i64, i64), revisar_carpetas: bool) {
    struct LecturaDir(*mut libc::DIR);
    impl Drop for LecturaDir {
        fn drop(&mut self) {
            unsafe { libc::closedir(self.0) };
        }
    }

    let fd = dir.as_raw_fd();

    let stream = unsafe { libc::fdopendir(fd) };
    if stream.is_null() {
        return;
    }
    let fd = dir.into_raw_fd();
    let stream = LecturaDir(stream);
    loop {
        let entrada = unsafe { libc::readdir(stream.0).as_ref() };
        let Some(entrada) = entrada else { break };
        let nombre = unsafe { CStr::from_ptr(entrada.d_name.as_ptr()) };
        if let Some(stat) = metadatos_adjunto(fd, nombre) {
            match stat.st_mode & libc::S_IFMT {
                libc::S_IFREG if (stat.st_mtime, stat.st_mtime_nsec) < limite => {
                    unsafe { libc::unlinkat(fd, nombre.as_ptr(), 0) };
                }
                libc::S_IFDIR if revisar_carpetas && es_carpeta_del_dia(nombre.to_bytes()) => {
                    let hijo = unsafe { libc::openat(fd, nombre.as_ptr(), ABRIR_DIRECTORIO) };
                    if hijo >= 0 {
                        purgar_directorio(unsafe { File::from_raw_fd(hijo) }, limite, false);
                    }
                }
                _ => {}
            }
        }
    }
}

fn metadatos_adjunto(fd: RawFd, nombre: &CStr) -> Option<libc::stat> {
    let mut stat = std::mem::MaybeUninit::uninit();

    let r = unsafe { libc::fstatat(fd, nombre.as_ptr(), stat.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    (r == 0).then(|| unsafe { stat.assume_init() })
}

fn es_carpeta_del_dia(nombre: &[u8]) -> bool {
    (nombre.len() == 8 && nombre.iter().all(u8::is_ascii_digit))
        || nombre.strip_prefix(b"d").is_some_and(|dia| !dia.is_empty() && dia.iter().all(u8::is_ascii_digit))
}

fn chrono_dia() -> String {
    std::process::Command::new("/bin/date")
        .arg("+%Y%m%d")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or_else(|| {
            let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86_400).unwrap_or(0);
            format!("d{d}")
        })
}

fn nombre_seguro(nombre: &str) -> String {
    let limpio: String = nombre
        .chars()
        .map(|c| if c == '/' || c == '\\' || c == ':' || c.is_control() { '_' } else { c })
        .collect::<String>()
        .trim_start_matches('.')
        .chars()
        .take(120)
        .collect();
    if limpio.trim().is_empty() { "archivo".to_owned() } else { limpio }
}

fn escribir_en_destino_unico(dir: &Path, nombre: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    use std::io::Write;
    let limpio = nombre_seguro(nombre);
    let (base, ext) = match limpio.rsplit_once('.') {
        Some((b, e)) if !b.is_empty() => (b.to_owned(), format!(".{e}")),
        _ => (limpio.clone(), String::new()),
    };
    for i in 1..10_000u32 {
        let p = if i == 1 { dir.join(&limpio) } else { dir.join(format!("{base}-{i}{ext}")) };
        let mut op = fs::OpenOptions::new();
        op.write(true).create_new(true);
        #[cfg(unix)]
        op.mode(0o600);
        match op.open(&p) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(bytes).and_then(|_| f.sync_all()) {
                    let _ = fs::remove_file(&p);
                    return Err(format!("No se pudo guardar el adjunto: {e}"));
                }
                return Ok(p);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("No se pudo guardar el adjunto: {e}")),
        }
    }
    Err("No hay un nombre libre para el adjunto".into())
}

fn guardar_copia(nombre: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let base = super::sistema::soporte().join("adjuntos");
    let destino = escribir_en_destino_unico(&carpeta_del_dia(&base)?, nombre, bytes)?;
    purgar(&base, SystemTime::now());
    Ok(destino)
}

pub fn preparar(rutas: &[String]) -> Vec<Preparado> {
    let home = super::sistema::home();
    rutas
        .iter()
        .filter(|r| !r.trim().is_empty())
        .map(|r| preparar_una(r, &home))
        .collect()
}

fn preparar_una(r: &str, home: &Path) -> Preparado {
    let p = PathBuf::from(r);
    let real = fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
    let nombre = real.file_name().and_then(|n| n.to_str()).unwrap_or("archivo").to_owned();
    let meta = fs::metadata(&real).ok();
    let carpeta = meta.as_ref().is_some_and(|m| m.is_dir());
    let imagen = !carpeta && es_imagen(&real);
    let efimera = es_efimera(&real, home) || es_efimera(&p, home);
    let mut ruta = r.to_owned();
    if efimera && !imagen && !carpeta && meta.as_ref().is_some_and(|m| m.is_file() && m.len() <= MAX_COPIA) {
        if let Ok(copia) = fs::read(&real).map_err(|e| e.to_string())
            .and_then(|bytes| guardar_copia(&nombre, &bytes))
        {
            ruta = copia.to_string_lossy().into_owned();
        }
    }
    Preparado { ruta, original: r.to_owned(), nombre, efimera, imagen, carpeta }
}

pub fn guardar_bytes(nombre: &str, datos_b64: &str) -> Result<String, String> {
    let bytes = STANDARD.decode(datos_b64.trim()).map_err(|_| "Datos del archivo inválidos".to_owned())?;
    if bytes.len() as u64 > MAX_COPIA {
        return Err("El archivo es demasiado grande para adjuntarlo".into());
    }
    let dst = guardar_copia(nombre, &bytes)?;
    Ok(dst.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archivo_con_mtime(ruta: &Path, mtime: SystemTime) -> File {
        fs::write(ruta, b"adjunto sintetico").unwrap();
        let archivo = File::open(ruta).unwrap();
        archivo.set_modified(mtime).unwrap();
        archivo
    }

    #[test]
    fn clasifica_rutas_efimeras() {
        let h = Path::new("/Users/alguien");
        for e in [
            "/private/var/folders/xy/T/captura.png",
            "/tmp/x.pdf",
            "/Users/alguien/Library/Containers/com.app/Data/tmp/f.pdf",
            "/Users/alguien/Library/Group Containers/grupo.app/Message/Media/a.jpg",
            "/Users/alguien/Library/Caches/navegador/descarga.zip",
        ] {
            assert!(es_efimera(Path::new(e), h), "{e}");
        }
        for f in ["/Users/alguien/Documents/informe.pdf", "/Users/alguien/Downloads/a.zip", "/Users/alguien/Desktop/c.png"] {
            assert!(!es_efimera(Path::new(f), h), "{f}");
        }
    }

    #[test]
    fn nombre_de_copia_es_seguro_y_unico_aun_en_paralelo() {
        let d = std::env::temp_dir().join(format!("adj-test-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let a = escribir_en_destino_unico(&d, "../../etc/passwd", b"a").unwrap();
        assert_eq!(a.parent(), Some(d.as_path()));
        let hilos: Vec<_> = (0..8)
            .map(|i| {
                let d = d.clone();
                std::thread::spawn(move || escribir_en_destino_unico(&d, "doc.pdf", format!("{i}").as_bytes()).unwrap())
            })
            .collect();
        let mut rutas: Vec<_> = hilos.into_iter().map(|h| h.join().unwrap()).collect();
        rutas.sort();
        rutas.dedup();
        assert_eq!(rutas.len(), 8, "ninguna copia pisa a otra");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&rutas[0]).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn copia_efimera_que_no_es_imagen_y_respeta_las_del_equipo() {
        let _soporte = super::super::sistema::SoporteAislado::nuevo("adjuntos");
        let tmp = escribir_en_destino_unico(Path::new("/tmp"), "adj-efimero.txt", b"hola").unwrap();
        let r = preparar(&[tmp.to_string_lossy().into_owned()]);
        assert!(r[0].efimera && !r[0].imagen);
        assert_ne!(r[0].ruta, r[0].original, "se copió a la carpeta persistente");
        assert_eq!(fs::read(&r[0].ruta).unwrap(), b"hola");

        let estable = Path::new("/bin/sh");
        assert!(estable.is_file());
        let r = preparar(&[estable.to_string_lossy().into_owned()]);
        assert!(!r[0].efimera);
        assert_eq!(r[0].ruta, r[0].original);
        fs::remove_file(tmp).unwrap();
    }

    #[test]
    fn guardar_bytes_conserva_la_ruta_legible_y_los_permisos() {
        use std::os::unix::fs::PermissionsExt;
        let soporte = super::super::sistema::SoporteAislado::nuevo("s5-adjuntos-bytes");
        let base = soporte.dir.join("adjuntos");
        let historica = base.join("20000101");
        fs::create_dir_all(&historica).unwrap();
        let vencido = historica.join("vencido.txt");
        archivo_con_mtime(&vencido, SystemTime::now() - RETENCION - Duration::from_secs(60));
        let ruta = PathBuf::from(guardar_bytes("adjunto.txt", &STANDARD.encode(b"bytes sinteticos")).unwrap());
        assert!(!vencido.exists());
        let carpeta_dia = ruta.parent().unwrap();
        assert_eq!(carpeta_dia.parent(), Some(base.as_path()));
        for (ruta, modo) in [(base.as_path(), 0o700), (carpeta_dia, 0o700), (ruta.as_path(), 0o600)] {
            assert_eq!(fs::metadata(ruta).unwrap().permissions().mode() & 0o777, modo);
        }
        assert_eq!(fs::read(ruta).unwrap(), b"bytes sinteticos");
    }

    #[test]
    fn purga_por_mtime_es_idempotente_y_respeta_lecturas_y_enlaces() {
        use std::io::Read;
        use std::os::unix::fs::symlink;

        let soporte = super::super::sistema::SoporteAislado::nuevo("s5-purga");
        let base = soporte.dir.join("adjuntos");
        let dia = base.join("20000101");
        let fuera = soporte.dir.join("fuera");
        fs::create_dir_all(&dia).unwrap();
        fs::create_dir_all(&fuera).unwrap();
        let ahora = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let limite = ahora - RETENCION;
        let antiguo = limite - Duration::from_secs(1);
        let vencido = dia.join("vencido.txt");
        let mut abierto = archivo_con_mtime(&vencido, antiguo);
        let reciente = dia.join("reciente.txt");
        archivo_con_mtime(&reciente, limite + Duration::from_secs(1));
        let al_limite = dia.join("limite.txt");
        archivo_con_mtime(&al_limite, limite);
        let externo = fuera.join("externo.txt");
        archivo_con_mtime(&externo, antiguo);
        symlink(&fuera, base.join("20000102")).unwrap();
        symlink(&externo, dia.join("enlace.txt")).unwrap();
        let raiz_enlazada = soporte.dir.join("enlace");
        symlink(&fuera, &raiz_enlazada).unwrap();

        purgar(&base, ahora);
        purgar(&base, ahora);
        purgar(&raiz_enlazada, ahora);
        assert!(!vencido.exists());
        let mut bytes = Vec::new();
        abierto.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"adjunto sintetico");
        for ruta in [reciente, al_limite, externo, dia.join("enlace.txt")] {
            assert!(ruta.is_file(), "{}", ruta.display());
        }
    }
}
