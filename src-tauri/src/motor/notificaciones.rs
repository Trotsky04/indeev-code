//! Notificaciones nativas de macOS.

use serde_json::Value;
use tauri::AppHandle;

#[cfg(target_os = "macos")]
mod mac {
    use block2::{Block, RcBlock};
    use objc2::{
        define_class, msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Bool, NSObject},
        AllocAnyThread,
    };
    use objc2_foundation::{NSObjectProtocol, NSString};
    use serde_json::{json, Value};
    use std::ptr::NonNull;
    use std::sync::{mpsc, Mutex, OnceLock};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tauri::{AppHandle, Emitter, Manager};

    #[link(name = "UserNotifications", kind = "framework")]
    extern "C" {}

    const UN_AUTH_OPTIONS: usize = (1 << 0) | (1 << 1) | (1 << 2);

    const UN_PRESENT_FOREGROUND: usize = (1 << 1) | (1 << 3) | (1 << 4);

    static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

    static DELEGATE_GUARD: OnceLock<Mutex<usize>> = OnceLock::new();

    pub struct IndeevNotifDelegateIvars;

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "IndeevCodeNotificationDelegate"]
        #[ivars = IndeevNotifDelegateIvars]
        pub struct IndeevNotifDelegate;

        impl IndeevNotifDelegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &AnyObject,
                _notification: &AnyObject,
                completion_handler: &Block<dyn Fn(usize)>,
            ) {
                completion_handler.call((UN_PRESENT_FOREGROUND,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive_response(
                &self,
                _center: &AnyObject,
                response: &AnyObject,
                completion_handler: &Block<dyn Fn()>,
            ) {
                unsafe {
                    let notif: *mut AnyObject = msg_send![response, notification];
                    if !notif.is_null() {
                        let req: *mut AnyObject = msg_send![notif, request];
                        if !req.is_null() {
                            let ident: *const NSString = msg_send![req, identifier];
                            if !ident.is_null() {
                                let id_str = (*ident).to_string();
                                activar_app_por_clic(&id_str);
                            }
                        }
                    }
                }
                completion_handler.call(());
            }
        }

        unsafe impl NSObjectProtocol for IndeevNotifDelegate {}
    );

    impl IndeevNotifDelegate {
        fn nuevo() -> Retained<Self> {
            let this = Self::alloc().set_ivars(IndeevNotifDelegateIvars);
            unsafe { msg_send![super(this), init] }
        }
    }

    fn activar_app_por_clic(ident: &str) {
        let hilo = ident
            .strip_prefix("indeev:")
            .and_then(|s| s.split(':').next())
            .filter(|h| !h.is_empty() && *h != "0")
            .map(str::to_owned);

        if let Some(app) = APP_HANDLE.get() {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
            let _ = app.emit("notif_clic", json!({ "hilo": hilo, "id": ident }));
        }
    }

    fn tiene_bundle_valido() -> bool {
        unsafe {
            let Some(cls) = AnyClass::get(c"NSBundle") else {
                return false;
            };
            let main: *mut AnyObject = msg_send![cls, mainBundle];
            if main.is_null() {
                return false;
            }
            let bid: *const NSString = msg_send![main, bundleIdentifier];
            if bid.is_null() {
                return false;
            }
            !(*bid).to_string().trim().is_empty()
        }
    }

    unsafe fn centro() -> Option<*mut AnyObject> {
        if !tiene_bundle_valido() {
            return None;
        }
        let cls = AnyClass::get(c"UNUserNotificationCenter")?;
        let c: *mut AnyObject = msg_send![cls, currentNotificationCenter];
        (!c.is_null()).then_some(c)
    }

    pub fn iniciar(app: AppHandle) {
        let _ = APP_HANDLE.set(app);
        if DELEGATE_GUARD.get().is_some() {
            return;
        }
        unsafe {
            let Some(c) = centro() else {
                return;
            };
            let del = IndeevNotifDelegate::nuevo();
            let raw_ptr = Retained::into_raw(del);
            let _: () = msg_send![c, setDelegate: raw_ptr];
            let _ = DELEGATE_GUARD.set(Mutex::new(raw_ptr as usize));

        }
    }

    fn consultar_estado_interno() -> (isize, isize, isize) {
        unsafe {
            let Some(c) = centro() else {
                return (-1, 0, 0);
            };
            let (tx, rx) = mpsc::channel();
            let tx_m = Mutex::new(Some(tx));
            let bloque = RcBlock::new(move |settings: NonNull<AnyObject>| {
                let s = settings.as_ptr();
                let auth: isize = msg_send![s, authorizationStatus];
                let alert: isize = msg_send![s, alertSetting];
                let sound: isize = msg_send![s, soundSetting];
                if let Ok(mut g) = tx_m.lock() {
                    if let Some(sender) = g.take() {
                        let _ = sender.send((auth, alert, sound));
                    }
                }
            });
            let _: () = msg_send![c, getNotificationSettingsWithCompletionHandler: &*bloque];
            rx.recv_timeout(Duration::from_secs(3)).unwrap_or((-1, 0, 0))
        }
    }

    fn solicitar_permiso_interno(espera: Duration) -> Result<bool, String> {
        unsafe {
            let Some(c) = centro() else {
                return Ok(false);
            };
            let (tx, rx) = mpsc::channel();
            let tx_m = Mutex::new(Some(tx));
            let bloque = RcBlock::new(move |granted: Bool, err: *mut AnyObject| {
                let err_txt = if !err.is_null() {
                    let desc: *const NSString = msg_send![err, localizedDescription];
                    if !desc.is_null() {
                        Some((*desc).to_string())
                    } else {
                        Some("Error de autorización en macOS".to_owned())
                    }
                } else {
                    None
                };
                if let Ok(mut g) = tx_m.lock() {
                    if let Some(sender) = g.take() {
                        let _ = sender.send((granted.as_bool(), err_txt));
                    }
                }
            });
            let _: () = msg_send![
                c,
                requestAuthorizationWithOptions: UN_AUTH_OPTIONS,
                completionHandler: &*bloque
            ];
            match rx.recv_timeout(espera) {
                Ok((ok, None)) => Ok(ok),
                Ok((ok, Some(e))) => {
                    if ok {
                        Ok(true)
                    } else {
                        Err(e)
                    }
                }
                Err(_) => {
                    let (auth, _, _) = consultar_estado_interno();
                    Ok(auth == 2 || auth == 3)
                }
            }
        }
    }

    fn nombre_estado(code: isize) -> &'static str {
        match code {
            0 => "not_determined",
            1 => "denied",
            2 => "authorized",
            3 => "provisional",
            4 => "ephemeral",
            _ => "no_bundle",
        }
    }

    pub fn estado(pedir: bool) -> Value {
        let (mut auth, mut alert, mut sound) = consultar_estado_interno();
        let mut error_solicitud: Option<String> = None;
        if pedir && auth == 0 {
            match solicitar_permiso_interno(Duration::from_secs(15)) {
                Ok(_) => {
                    let nuevo = consultar_estado_interno();
                    auth = nuevo.0;
                    alert = nuevo.1;
                    sound = nuevo.2;
                }
                Err(e) => error_solicitud = Some(e),
            }
        }
        let concedido = auth == 2 || auth == 3 || auth == 4;
        json!({
            "concedido": concedido,
            "estado": nombre_estado(auth),
            "alertaActiva": alert == 2,
            "sonidoActivo": sound == 2,
            "bundle": tiene_bundle_valido(),
            "error": error_solicitud,
        })
    }

    fn reproducir_sonido_respaldo(nombre: &str) {
        let limpio: String = nombre
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if limpio.is_empty() {
            return;
        }
        let ruta = format!("/System/Library/Sounds/{limpio}.aiff");
        if std::path::Path::new(&ruta).is_file() {
            if let Ok(mut ch) = std::process::Command::new("/usr/bin/afplay")
                .args(["-v", "0.75", &ruta])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                std::thread::spawn(move || {
                    let _ = ch.wait();
                });
            }
        }
    }

    pub fn enviar(
        titulo: &str,
        subtitulo: Option<&str>,
        cuerpo: &str,
        sonido: Option<&str>,
        hilo: Option<&str>,
    ) -> Result<Value, String> {
        if !tiene_bundle_valido() {
            let esc_osa = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
            let mut script = format!(
                "display notification \"{}\" with title \"{}\"",
                esc_osa(cuerpo),
                esc_osa(titulo)
            );
            if let Some(sub) = subtitulo.filter(|s| !s.trim().is_empty()) {
                script.push_str(&format!(" subtitle \"{}\"", esc_osa(sub)));
            }
            if let Some(snd) = sonido.filter(|s| !s.trim().is_empty()) {
                script.push_str(&format!(" sound name \"{}\"", esc_osa(snd)));
            }
            let _ = std::process::Command::new("/usr/bin/osascript")
                .args(["-e", &script])
                .status();
            return Ok(json!({ "enviado": true, "via": "osascript" }));
        }

        let (mut auth, alert_setting, sound_setting) = consultar_estado_interno();
        if auth == 0 {
            let _ = solicitar_permiso_interno(Duration::from_secs(15));
            auth = consultar_estado_interno().0;
        }
        if auth == 1 {
            return Err("Las notificaciones de indeev-code están desactivadas en macOS. Actívalas en Ajustes del Sistema › Notificaciones › indeev-code.".into());
        }
        if auth != 2 && auth != 3 && auth != 4 {
            return Err("macOS aún no concedió permiso de notificaciones a indeev-code.".into());
        }

        unsafe {
            let c = centro().ok_or("No se pudo acceder a UNUserNotificationCenter")?;
            let cls_content = AnyClass::get(c"UNMutableNotificationContent")
                .ok_or("UNMutableNotificationContent no disponible")?;
            let content: Retained<AnyObject> = msg_send![cls_content, new];

            let ns_tit = NSString::from_str(titulo);
            let _: () = msg_send![&*content, setTitle: &*ns_tit];

            if let Some(sub) = subtitulo.filter(|s| !s.trim().is_empty()) {
                let ns_sub = NSString::from_str(sub);
                let _: () = msg_send![&*content, setSubtitle: &*ns_sub];
            }

            let ns_body = NSString::from_str(cuerpo);
            let _: () = msg_send![&*content, setBody: &*ns_body];

            let quiere_sonido = sonido.map(|s| !s.trim().is_empty()).unwrap_or(false);
            if let Some(snd_nom) = sonido.filter(|s| !s.trim().is_empty()) {
                if let Some(cls_snd) = AnyClass::get(c"UNNotificationSound") {
                    let archivo = if snd_nom.ends_with(".aiff") || snd_nom.ends_with(".caf") {
                        snd_nom.to_owned()
                    } else {
                        format!("{snd_nom}.aiff")
                    };
                    let ruta_sis = format!("/System/Library/Sounds/{archivo}");
                    let snd_obj: *mut AnyObject = if std::path::Path::new(&ruta_sis).is_file() {
                        msg_send![cls_snd, defaultSound]
                    } else {
                        let ns_arch = NSString::from_str(&archivo);
                        msg_send![cls_snd, soundNamed: &*ns_arch]
                    };
                    if !snd_obj.is_null() {
                        let _: () = msg_send![&*content, setSound: snd_obj];
                    }
                }
            }

            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let ident_str = format!("indeev:{}:{nonce}", hilo.unwrap_or("0"));
            let ns_ident = NSString::from_str(&ident_str);

            let cls_req = AnyClass::get(c"UNNotificationRequest")
                .ok_or("UNNotificationRequest no disponible")?;
            let null_trigger: *const AnyObject = std::ptr::null();
            let req: Retained<AnyObject> = msg_send![
                cls_req,
                requestWithIdentifier: &*ns_ident,
                content: &*content,
                trigger: null_trigger
            ];

            let (tx, rx) = mpsc::channel();
            let tx_m = Mutex::new(Some(tx));
            let bloque = RcBlock::new(move |err: *mut AnyObject| {
                let err_txt = if !err.is_null() {
                    let desc: *const NSString = msg_send![err, localizedDescription];
                    if !desc.is_null() {
                        Some((*desc).to_string())
                    } else {
                        Some("Error al entregar notificación a macOS".to_owned())
                    }
                } else {
                    None
                };
                if let Ok(mut g) = tx_m.lock() {
                    if let Some(sender) = g.take() {
                        let _ = sender.send(err_txt);
                    }
                }
            });

            let _: () = msg_send![c, addNotificationRequest: &*req, withCompletionHandler: &*bloque];
            if let Ok(Some(err_msg)) = rx.recv_timeout(Duration::from_secs(3)) {
                return Err(err_msg);
            }

            if quiere_sonido {
                if let Some(snd_nom) = sonido {
                    if sound_setting != 2 || snd_nom != "default" {
                        reproducir_sonido_respaldo(snd_nom);
                    }
                }
            }
            Ok(json!({
                "enviado": true,
                "id": ident_str,
                "via": "UNUserNotificationCenter",
                "alertaEnSistema": alert_setting == 2,
            }))
        }
    }

    pub fn abrir_ajustes_sistema() -> Result<(), String> {
        std::process::Command::new("/usr/bin/open")
            .arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
            .status()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

pub fn iniciar(app: AppHandle) {
    #[cfg(target_os = "macos")]
    mac::iniciar(app);
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

pub fn estado(pedir: bool) -> Value {
    #[cfg(target_os = "macos")]
    {
        mac::estado(pedir)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pedir;
        json!({ "concedido": true, "estado": "authorized", "alertaActiva": true, "sonidoActivo": true, "bundle": true })
    }
}

pub fn enviar(
    titulo: &str,
    subtitulo: Option<&str>,
    cuerpo: &str,
    sonido: Option<&str>,
    hilo: Option<&str>,
) -> Result<Value, String> {
    #[cfg(target_os = "macos")]
    {
        mac::enviar(titulo, subtitulo, cuerpo, sonido, hilo)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (titulo, subtitulo, cuerpo, sonido, hilo);
        Ok(json!({ "enviado": true, "via": "noop" }))
    }
}

pub fn abrir_ajustes_sistema() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        mac::abrir_ajustes_sistema()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(())
    }
}
