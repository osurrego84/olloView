//! Navegadores instalados (Chrome, Edge, Brave, Firefox, Opera…) para abrir los enlaces que
//! arman los flujos. Solo se abren cuando el usuario pulsa el botón.

use std::path::PathBuf;
use std::sync::OnceLock;

#[derive(Clone, Debug)]
pub struct Browser {
    /// Id que se guarda en el paso ("" = el predeterminado de Windows).
    pub id: &'static str,
    pub name: &'static str,
    /// Ejecutable (None = el predeterminado de Windows).
    pub path: Option<PathBuf>,
}

/// Dónde suele instalarse cada navegador, relativo a Program Files, Program Files (x86)
/// o AppData\Local.
const KNOWN: [(&str, &str, &str); 7] = [
    ("chrome", "Google Chrome", r"Google\Chrome\Application\chrome.exe"),
    ("edge", "Microsoft Edge", r"Microsoft\Edge\Application\msedge.exe"),
    ("brave", "Brave", r"BraveSoftware\Brave-Browser\Application\brave.exe"),
    ("firefox", "Mozilla Firefox", r"Mozilla Firefox\firefox.exe"),
    ("opera", "Opera", r"Programs\Opera\opera.exe"),
    ("opera-gx", "Opera GX", r"Programs\Opera GX\opera.exe"),
    ("vivaldi", "Vivaldi", r"Vivaldi\Application\vivaldi.exe"),
];

/// El predeterminado y los navegadores encontrados en este equipo (se buscan una vez).
pub fn installed() -> &'static [Browser] {
    static LIST: OnceLock<Vec<Browser>> = OnceLock::new();
    LIST.get_or_init(|| {
        let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .iter()
            .filter_map(|v| std::env::var_os(v).map(PathBuf::from))
            .collect();
        let mut list = vec![Browser { id: "", name: "Navegador predeterminado", path: None }];
        for (id, name, rel) in KNOWN {
            if let Some(path) = roots.iter().map(|r| r.join(rel)).find(|p| p.is_file()) {
                list.push(Browser { id, name, path: Some(path) });
            }
        }
        list
    })
}

/// Nombre que se muestra para un id guardado.
pub fn name_of(id: &str) -> String {
    match installed().iter().find(|b| b.id == id) {
        Some(b) => b.name.to_string(),
        None => match KNOWN.iter().find(|(k, _, _)| *k == id) {
            Some((_, name, _)) => format!("{name} (no instalado)"),
            None => "Navegador predeterminado".to_string(),
        },
    }
}

/// Abre `url` en el navegador `id` (o en el predeterminado si no está instalado).
pub fn open(id: &str, url: &str) -> Result<(), String> {
    let url = url.trim();
    // Solo enlaces web: así nunca se ejecuta un archivo ni se pasan opciones al navegador.
    if !(url.starts_with("http://") || url.starts_with("https://")) || url.chars().any(char::is_whitespace) {
        return Err("Solo se pueden abrir enlaces http:// o https:// sin espacios.".into());
    }
    let browser = installed().iter().find(|b| b.id == id && b.path.is_some());
    let result = match browser.and_then(|b| b.path.as_ref()) {
        Some(path) => std::process::Command::new(path).arg(url).spawn(),
        None => std::process::Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", url]).spawn(),
    };
    result.map(|_| ()).map_err(|e| format!("No se pudo abrir el navegador: {e}"))
}
