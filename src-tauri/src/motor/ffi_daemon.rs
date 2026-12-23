//! Frontera FFI mínima del daemon con macOS.

use std::fs::File;
use std::io;
use std::net::Ipv4Addr;
use std::os::unix::io::{AsRawFd, RawFd};

pub(super) fn direcciones_ipv4_locales() -> io::Result<Vec<Ipv4Addr>> {
    let mut interfaces = std::ptr::null_mut();
    // SAFETY: puntero de salida válido. getifaddrs deja una lista propia de libc si tiene éxito.
    if unsafe { libc::getifaddrs(&mut interfaces) } != 0 {
        return Err(io::Error::last_os_error());
    }
    struct Interfaces(*mut libc::ifaddrs);
    impl Drop for Interfaces {
        fn drop(&mut self) {
            // SAFETY: la guarda es la única propietaria de la lista que devolvió getifaddrs.
            unsafe { libc::freeifaddrs(self.0) }
        }
    }
    let lista = Interfaces(interfaces);
    let mut cursor = lista.0;
    let mut direcciones = Vec::new();
    // SAFETY: cursor recorre la lista viva de libc.
    while let Some(interfaz) = unsafe { cursor.as_ref() } {
        // SAFETY: ifa_addr es nulo o pertenece a la misma lista viva.
        if let Some(addr) = unsafe { interfaz.ifa_addr.as_ref() } {
            if i32::from(addr.sa_family) == libc::AF_INET {
                // SAFETY: AF_INET identifica un sockaddr_in completo.
                let ipv4 = unsafe { &*interfaz.ifa_addr.cast::<libc::sockaddr_in>() };
                direcciones.push(Ipv4Addr::from(ipv4.sin_addr.s_addr.to_ne_bytes()));
            }
        }
        cursor = interfaz.ifa_next;
    }
    direcciones.sort_unstable();
    direcciones.dedup();
    Ok(direcciones)
}

pub fn peer_euid(fd: RawFd) -> Result<u32, String> {
    let mut euid: libc::uid_t = 0;
    let mut egid: libc::gid_t = 0;
    // SAFETY: `fd` es un descriptor válido de un socket Unix abierto por el llamador durante toda la llamada y
    // `euid`/`egid` son punteros a variables locales vivas.
    let rc = unsafe { libc::getpeereid(fd, &mut euid, &mut egid) };
    if rc != 0 {
        return Err("No se pudo verificar la identidad UNIX del proceso cliente (getpeereid)".into());
    }
    Ok(euid)
}

pub fn euid_propio() -> u32 {
    // SAFETY: `geteuid` no recibe argumentos, no falla y no toca memoria del proceso.
    unsafe { libc::geteuid() }
}

pub fn verificar_peer_mismo_uid_fd(fd: RawFd) -> Result<u32, String> {
    let euid = peer_euid(fd)?;
    let propio = euid_propio();
    if euid != propio {
        return Err(format!("Conexión rechazada por UID distinto (peer={euid}, esperado={propio})"));
    }
    Ok(euid)
}

pub fn setsid_tolerante() -> Result<(), String> {
    // SAFETY: `setsid` no recibe punteros; sólo cambia la sesión/grupo del proceso actual.
    let rc = unsafe { libc::setsid() };
    if rc == -1 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EPERM) {
            return Ok(());
        }
        return Err(format!("setsid falló: {err}"));
    }
    Ok(())
}

pub fn flock_exclusivo_no_bloqueante(f: &File) -> Result<bool, String> {
    // SAFETY: `f.as_raw_fd()` es un descriptor válido mientras `f` vive (prestado durante toda la llamada).
    let rc = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
        return Ok(false);
    }
    Err(format!("flock falló: {err}"))
}

pub(super) struct CerrojoDaemon(File);

impl CerrojoDaemon {
    pub(super) fn intentar(archivo: File) -> Result<Option<Self>, String> {
        if flock_exclusivo_no_bloqueante(&archivo)? {
            return Ok(Some(Self(archivo)));
        }
        Ok(None)
    }
}

impl Drop for CerrojoDaemon {
    fn drop(&mut self) {
        // SAFETY: el guard conserva abierto el descriptor exclusivo hasta después de LOCK_UN.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

pub fn proceso_existe(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    // SAFETY: la señal 0 no se entrega: sólo comprueba existencia/permisos del destino.
    let rc = unsafe { libc::kill(pid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(target_os = "macos")]
fn identidad_proceso(pid: u32) -> Option<(u64,u32)> {
    let pid = i32::try_from(pid).ok().filter(|p| *p > 0)?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let bytes = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: el búfer es escribible y del tamaño exacto de PROC_PIDTBSDINFO.
    let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), bytes) };
    if n != bytes {
        return None;
    }
    // SAFETY: proc_pidinfo devolvió la estructura completa.
    let info = unsafe { info.assume_init() };
    Some((info.pbi_start_tvsec.checked_mul(1_000_000)?.checked_add(info.pbi_start_tvusec)?,info.pbi_ppid))
}

#[cfg(not(target_os = "macos"))]
fn identidad_proceso(pid: u32) -> Option<(u64,u32)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;

    let campos: Vec<_> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    Some((campos.get(19)?.parse().ok()?,campos.get(1)?.parse().ok()?))
}

pub fn inicio_proceso(pid: u32) -> Option<u64> {
    identidad_proceso(pid).map(|(inicio,_)|inicio)
}

pub fn pertenece_al_proceso(mut pid:u32,dueño:u32,inicio:u64) -> bool {
    if dueño<=1 {return false;}
    for _ in 0..128 {
        let Some((cuando,padre))=identidad_proceso(pid) else {return false;};
        if pid==dueño {return cuando==inicio;}
        if padre<=1 || padre==pid || cuando<inicio {return false;}
        pid=padre;
    }
    false
}

#[cfg(target_os = "macos")]
pub fn peer_pid(fd: RawFd) -> Option<u32> {
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of_val(&pid) as libc::socklen_t;
    // SAFETY: fd es un socket Unix conectado y len describe el búfer escribible de pid.
    let rc = unsafe { libc::getsockopt(fd, libc::SOL_LOCAL, libc::LOCAL_PEERPID, (&mut pid as *mut libc::pid_t).cast(), &mut len) };
    (rc == 0 && len as usize == std::mem::size_of_val(&pid) && pid > 0).then_some(pid as u32)
}

#[cfg(not(target_os = "macos"))]
pub fn peer_pid(_fd: RawFd) -> Option<u32> {
    None
}

pub fn grupo_existe(pgid: i32) -> bool {
    if pgid <= 1 {
        return false;
    }
    // SAFETY: la señal 0 no se entrega; `-pgid` direcciona al grupo de procesos `pgid` (> 1).
    let rc = unsafe { libc::kill(-pgid, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub fn espacio_disponible(ruta:&std::path::Path)->Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let ruta=std::ffi::CString::new(ruta.as_os_str().as_bytes()).ok()?;
    let mut datos=std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: la ruta termina en NUL y statvfs escribe la estructura completa al retornar cero.
    if unsafe {libc::statvfs(ruta.as_ptr(),datos.as_mut_ptr())}!=0 {return None;}
    // SAFETY: statvfs devolvió éxito y llenó el búfer.
    let datos=unsafe{datos.assume_init()};
    Some((datos.f_bavail as u64).saturating_mul(datos.f_frsize as u64))
}

#[cfg(target_os = "macos")]
pub fn iniciar_actividad_anti_app_nap(motivo: &str) {
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
    let info = NSProcessInfo::processInfo();
    let razon = NSString::from_str(motivo);
    let actividad = info.beginActivityWithOptions_reason(NSActivityOptions::UserInitiatedAllowingIdleSystemSleep, &razon);

    std::mem::forget(actividad);
}

#[cfg(not(target_os = "macos"))]
pub fn iniciar_actividad_anti_app_nap(_motivo: &str) {}

#[cfg(target_os = "macos")]
pub fn correr_run_loop_mientras(seguir: impl Fn() -> bool) {
    use objc2_foundation::{NSDate, NSRunLoop};
    let rl = NSRunLoop::currentRunLoop();
    while seguir() {
        let limite = NSDate::dateWithTimeIntervalSinceNow(0.25);
        rl.runUntilDate(&limite);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn correr_run_loop_mientras(seguir: impl Fn() -> bool) {
    while seguir() {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

#[cfg(target_os = "macos")]
pub mod mac_sleep {
    use objc2::{
        define_class, msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, NSObject, Sel},
        sel, AllocAnyThread,
    };
    use objc2_foundation::{NSObjectProtocol, NSString};
    use std::sync::{Mutex, OnceLock};

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    static CALLBACK_REPOSO: OnceLock<Mutex<Option<Box<dyn Fn() + Send + Sync>>>> = OnceLock::new();
    static OBSERVER_GUARD: OnceLock<Mutex<usize>> = OnceLock::new();

    pub struct IndeevSleepObserverIvars;

    define_class!(
        // SAFETY: `NSObject` no impone requisitos de subclase y no se sobreescribe `dealloc`.
        #[unsafe(super(NSObject))]
        #[name = "IndeevCodeWorkspaceSleepObserver"]
        #[ivars = IndeevSleepObserverIvars]
        pub struct IndeevSleepObserver;

        impl IndeevSleepObserver {
            // SAFETY: firma `- (void)onWillSleep:(NSNotification *)n` correcta para el selector registrado.
            #[unsafe(method(onWillSleep:))]
            fn on_will_sleep(&self, _notif: &AnyObject) {
                if let Some(m) = CALLBACK_REPOSO.get() {
                    if let Ok(g) = m.lock() {
                        if let Some(ref cb) = *g {
                            cb();
                        }
                    }
                }
            }
        }

        // SAFETY: `NSObjectProtocol` lo cumple toda subclase de `NSObject`.
        unsafe impl NSObjectProtocol for IndeevSleepObserver {}
    );

    impl IndeevSleepObserver {
        fn nuevo() -> Retained<Self> {
            let this = Self::alloc().set_ivars(IndeevSleepObserverIvars);
            // SAFETY: `init` de `NSObject` sobre una instancia recién reservada con ivars inicializados.
            unsafe { msg_send![super(this), init] }
        }
    }

    pub fn instalar_observador_reposo(al_dormir: impl Fn() + Send + Sync + 'static) {
        let celda = CALLBACK_REPOSO.get_or_init(|| Mutex::new(None));
        if let Ok(mut g) = celda.lock() {
            *g = Some(Box::new(al_dormir));
        }
        if OBSERVER_GUARD.get().is_some() {
            return;
        }
        // SAFETY: mensajes Objective-C a clases/objetos de AppKit con firmas documentadas; se comprueba cada puntero
        // nulo antes de usarlo y el observador se retiene de por vida (`forget`) porque NSNotificationCenter no lo retiene.
        unsafe {
            let Some(ws_cls) = AnyClass::get(c"NSWorkspace") else {
                return;
            };
            let ws: *mut AnyObject = msg_send![ws_cls, sharedWorkspace];
            if ws.is_null() {
                return;
            }
            let nc: *mut AnyObject = msg_send![ws, notificationCenter];
            if nc.is_null() {
                return;
            }
            let obs = IndeevSleepObserver::nuevo();
            let ptr_val = Retained::as_ptr(&obs) as usize;
            let _ = OBSERVER_GUARD.set(Mutex::new(ptr_val));
            let nombre_notif = NSString::from_str("NSWorkspaceWillSleepNotification");
            let selector: Sel = sel!(onWillSleep:);
            let null_obj: *const AnyObject = std::ptr::null();
            let _: () = msg_send![
                nc,
                addObserver: &*obs,
                selector: selector,
                name: &*nombre_notif,
                object: null_obj
            ];
            std::mem::forget(obs);
        }
    }
}
