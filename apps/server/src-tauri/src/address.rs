//! «Адрес для друзей» (ADR-0037): which address goes into the friends link and is
//! announced for voice — the local network, a VPN (Radmin, Hamachi, Tailscale), the
//! public address of a hosting server, or one the owner types (a domain, a static IP).

use std::path::Path;

use oc_invite::Host;
use oc_server::network::{is_public, AddressKind, AddressOption};
use oc_server::ports::PortsState;

/// Said when the router's own address is "grey".
fn grey() -> &'static str {
    oc_i18n::tr!(
        "Провайдер даёт «серый» адрес (CGNAT): из интернета к этому ПК не \
         подключиться, даже с открытыми портами. Друзей можно позвать через \
         Radmin VPN, или сервер — на хостинг",
        "Your provider gives a “grey” address (CGNAT): this PC can’t be reached from \
         the internet, even with open ports. Invite friends over Radmin VPN, or put \
         the server on a hosting"
    )
}
use serde::{Deserialize, Serialize};

/// The window's own settings, next to the camp's data.
const SETTINGS_FILE: &str = "window.json";

/// What the owner chose.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AddressChoice {
    /// The network the internet goes through (as before ADR-0037).
    #[default]
    Auto,
    /// A detected network by its kind (`radmin`, `lan`, …): followed when its IP changes.
    Detected { which: String },
    /// Typed by the owner: a domain or an IP.
    Custom { host: String },
}

/// One detected address, for the window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddressOptionDto {
    pub kind: &'static str,
    pub ip: String,
    /// The router's address is "grey" (CGNAT): no way in from the internet.
    pub grey: bool,
}

/// The camp's ports on the router (ADR-0039), for the window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PortsDto {
    Opening,
    Open {
        external_ip: String,
        /// `true`: the port answered at the public address from inside.
        answers: Option<bool>,
    },
    Failed {
        message: String,
    },
}

impl PortsDto {
    /// `None`: nothing asked of the router.
    pub fn of(state: &PortsState) -> Option<Self> {
        match state {
            PortsState::Off => None,
            PortsState::Opening => Some(Self::Opening),
            PortsState::Open {
                external_ip,
                answers,
            } => Some(Self::Open {
                external_ip: external_ip.to_string(),
                answers: *answers,
            }),
            PortsState::Failed(message) => Some(Self::Failed {
                message: message.clone(),
            }),
        }
    }
}

/// Everything the window shows about the address.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reach {
    pub choice: AddressChoice,
    pub options: Vec<AddressOptionDto>,
    /// Why the link is not at the chosen address right now (the VPN is off).
    pub note: Option<String>,
    /// The ports on the router; `None` unless the internet address is chosen.
    pub ports: Option<PortsDto>,
}

impl Reach {
    pub fn new(choice: AddressChoice, options: &[AddressOption], note: Option<String>) -> Self {
        Self {
            choice,
            options: options
                .iter()
                .map(|o| AddressOptionDto {
                    kind: o.kind.as_str(),
                    ip: o.ip.to_string(),
                    grey: o.kind == AddressKind::Router && !is_public(o.ip),
                })
                .collect(),
            note,
            ports: None,
        }
    }
}

/// How the owner reads a kind.
fn title(kind: AddressKind) -> &'static str {
    match kind {
        AddressKind::Lan => oc_i18n::tr!("Локальная сеть", "Local network"),
        AddressKind::Public => oc_i18n::tr!("Внешний адрес", "Public address"),
        AddressKind::Radmin => "Radmin VPN",
        AddressKind::Hamachi => "Hamachi",
        AddressKind::Tailscale => "Tailscale",
        AddressKind::Router => oc_i18n::tr!("Интернет через роутер", "Internet via the router"),
    }
}

/// The address for links and voice from the choice and what is detected now, with a
/// note when the choice cannot be honoured (it falls back to the default route).
pub fn resolve(choice: &AddressChoice, options: &[AddressOption]) -> (Host, Option<String>) {
    let default = || {
        options
            .first()
            .map_or(Host::Ipv4(std::net::Ipv4Addr::LOCALHOST), |o| {
                Host::Ipv4(o.ip)
            })
    };
    match choice {
        AddressChoice::Auto => (default(), None),
        AddressChoice::Detected { which } => {
            let kind = AddressKind::parse(which);
            if let Some(found) = kind.and_then(|k| options.iter().find(|o| o.kind == k)) {
                if found.kind == AddressKind::Router && !is_public(found.ip) {
                    return (default(), Some(grey().to_owned()));
                }
                return (Host::Ipv4(found.ip), None);
            }
            let name: &str = kind.map_or(which, |k| title(k));
            (
                default(),
                Some(oc_i18n::trf!(
                    "{name} сейчас не найден — ссылка ведёт по основной сети. \
                     Включите его и выберите снова",
                    "{name} isn’t found now — the link goes over the main network. \
                     Turn it on and choose it again"
                )),
            )
        }
        AddressChoice::Custom { host } => match host.trim().parse::<Host>() {
            Ok(host) => (host, None),
            Err(_) => (
                default(),
                Some(oc_i18n::trf!(
                    "«{host}» — не адрес; ссылка ведёт по основной сети",
                    "“{host}” isn’t an address; the link goes over the main network"
                )),
            ),
        },
    }
}

/// Checks a typed address before it is kept: a domain or an IP, nothing else.
///
/// # Errors
/// A sentence for the window.
pub fn check_custom(host: &str) -> Result<(), String> {
    host.trim().parse::<Host>().map(drop).map_err(|_| {
        oc_i18n::tr!(
            "Введите домен (mycamp.duckdns.org) или IP (85.12.34.56)",
            "Enter a domain (mycamp.duckdns.org) or an IP (85.12.34.56)"
        )
        .into()
    })
}

#[derive(Default, Serialize, Deserialize)]
struct Settings {
    #[serde(default)]
    address: AddressChoice,
}

/// The kept choice; a missing or damaged file means the default.
pub fn load(dir: &Path) -> AddressChoice {
    std::fs::read(dir.join(SETTINGS_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Settings>(&b).ok())
        .unwrap_or_default()
        .address
}

/// Keeps the choice.
///
/// # Errors
/// The file cannot be written.
pub fn save(dir: &Path, address: &AddressChoice) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(&Settings {
        address: address.clone(),
    })
    .map_err(std::io::Error::other)?;
    let path = dir.join(SETTINGS_FILE);
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    const LAN: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 2);
    const RADMIN: Ipv4Addr = Ipv4Addr::new(26, 12, 34, 56);

    fn options() -> Vec<AddressOption> {
        vec![
            AddressOption {
                kind: AddressKind::Lan,
                ip: LAN,
            },
            AddressOption {
                kind: AddressKind::Radmin,
                ip: RADMIN,
            },
        ]
    }

    fn detected(which: &str) -> AddressChoice {
        AddressChoice::Detected {
            which: which.into(),
        }
    }

    #[test]
    fn the_chosen_network_is_followed_or_its_absence_said() {
        assert_eq!(
            resolve(&AddressChoice::Auto, &options()),
            (Host::Ipv4(LAN), None)
        );
        assert_eq!(
            resolve(&detected("radmin"), &options()),
            (Host::Ipv4(RADMIN), None)
        );
        let (host, note) = resolve(&detected("hamachi"), &options());
        assert_eq!(host, Host::Ipv4(LAN), "falls back to the main network");
        assert!(note.unwrap().starts_with("Hamachi сейчас не найден"));
        assert_eq!(
            resolve(&AddressChoice::Auto, &[]).0,
            Host::Ipv4(Ipv4Addr::LOCALHOST),
            "no network at all"
        );
    }

    #[test]
    fn a_grey_router_address_is_no_way_in() {
        let mut options = options();
        options.push(AddressOption {
            kind: AddressKind::Router,
            ip: Ipv4Addr::new(85, 143, 20, 11),
        });
        assert_eq!(
            resolve(&detected("router"), &options),
            (Host::Ipv4(Ipv4Addr::new(85, 143, 20, 11)), None)
        );
        options.last_mut().unwrap().ip = Ipv4Addr::new(100, 91, 68, 10);
        let (host, note) = resolve(&detected("router"), &options);
        assert_eq!(
            host,
            Host::Ipv4(LAN),
            "a grey address in a link helps nobody"
        );
        assert!(note.unwrap().contains("CGNAT"));
        assert!(Reach::new(detected("router"), &options, None).options[2].grey);
    }

    #[test]
    fn a_typed_address_is_a_domain_or_an_ip() {
        assert_eq!(
            resolve(
                &AddressChoice::Custom {
                    host: " Mycamp.DuckDNS.org ".into()
                },
                &options()
            ),
            (Host::Domain("mycamp.duckdns.org".into()), None)
        );
        assert!(check_custom("85.12.34.56").is_ok());
        assert!(check_custom("ourcamp.kz").is_ok());
        assert!(check_custom("http://x/y").is_err());
        assert!(check_custom("").is_err());
    }

    #[test]
    fn the_choice_is_kept_across_runs() {
        let dir = std::env::temp_dir().join(format!("oc-window-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load(&dir), AddressChoice::Auto, "nothing kept yet");
        save(&dir, &detected("radmin")).unwrap();
        assert_eq!(load(&dir), detected("radmin"));
        std::fs::write(dir.join(SETTINGS_FILE), "garbage").unwrap();
        assert_eq!(
            load(&dir),
            AddressChoice::Auto,
            "a damaged file is the default"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
