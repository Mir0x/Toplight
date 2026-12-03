//! AirPods appairés : modèle, nom, connexion, batterie, derniers connectés.
//!
//! Uniquement des requêtes PnP (~15 ms). L'énumération Bluetooth « AEP » de
//! Windows peut ne jamais répondre sur certains PC, on ne l'utilise donc pas.
//!
//! - Modèle : identifiant produit Apple (VID 0x004C + PID) dans l'identifiant d'instance.
//! - Nom : celui donné aux AirPods (nœud BTHENUM\Dev_<MAC>), même renommés.
//! - Connexion : une sortie audio active appartient au même conteneur d'appareil.
//! - Batterie : Windows n'en remonte qu'un niveau global ; le détail gauche/droite/boîtier
//!   vient des annonces Bluetooth LE « proximity pairing » que les AirPods émettent.

use std::collections::BTreeMap;
use windows::{
    core::{IInspectable, Interface, GUID, HSTRING},
    Devices::{
        Bluetooth::Advertisement::*,
        Enumeration::Pnp::*,
    },
    Foundation::{
        Collections::{IIterable, IMapView},
        DateTime, IReference, TypedEventHandler,
    },
    Storage::Streams::DataReader,
};

/// Gauche, droit, boîtier : (pourcentage, en charge).
pub type Buds = [Option<(u8, bool)>; 3];

/// Décode une annonce Apple (données fabricant, sans l'identifiant 0x004C).
/// Octets : 07 19 01 [modèle LE ×2] [état] [batteries G/D] [charge|boîtier] …
pub fn parse(d: &[u8], pid: u16) -> Option<Buds> {
    if d.len() < 8 || d[0] != 0x07 || u16::from_le_bytes([d[3], d[4]]) != pid {
        return None;
    }
    let lvl = |n: u8| (n <= 10).then_some(n * 10);
    // Bit 5 de l'état : l'écouteur « principal » est le gauche, sinon les quartets sont inversés.
    let flip = d[5] & 0x20 == 0;
    let (hi, lo) = (d[6] >> 4, d[6] & 0x0F);
    let (l, r) = if flip { (hi, lo) } else { (lo, hi) };
    let chg = d[7] >> 4;
    let (cl, cr) = if flip { (chg & 2 != 0, chg & 1 != 0) } else { (chg & 1 != 0, chg & 2 != 0) };
    Some([lvl(l).map(|v| (v, cl)), lvl(r).map(|v| (v, cr)), lvl(d[7] & 0x0F).map(|v| (v, chg & 4 != 0))])
}

/// Écoute passive des annonces Apple tant que le watcher vit (l'arrêter avec `Stop`).
// shortcut: les annonces portent une adresse aléatoire, on retient donc toute paire du même
// modèle captée à moins de -65 dBm ; deux paires identiques collées peuvent se mélanger.
pub fn watch(pid: u16, on: impl Fn(Buds) + Send + Sync + 'static) -> Option<BluetoothLEAdvertisementWatcher> {
    let w = BluetoothLEAdvertisementWatcher::new().ok()?;
    let filter = BluetoothLEManufacturerData::new().ok()?;
    filter.SetCompanyId(0x004C).ok()?;
    w.AdvertisementFilter().ok()?.Advertisement().ok()?.ManufacturerData().ok()?.Append(&filter).ok()?;
    w.Received(&TypedEventHandler::new(move |_, args: &Option<BluetoothLEAdvertisementReceivedEventArgs>| {
        let Some(a) = args else { return Ok(()) };
        if a.RawSignalStrengthInDBm()? < -65 {
            return Ok(());
        }
        for m in a.Advertisement()?.GetManufacturerDataByCompanyId(0x004C)? {
            let buf = m.Data()?;
            let mut d = vec![0u8; buf.Length()? as usize];
            DataReader::FromBuffer(&buf)?.ReadBytes(&mut d)?;
            if let Some(b) = parse(&d, pid) {
                on(b);
            }
        }
        Ok(())
    }))
    .ok()?;
    w.Start().ok()?;
    Some(w)
}

#[cfg(test)]
mod tests {
    #[test]
    fn parse_proximity() {
        // AirPods Pro (0x200E), gauche principal, G 80 % D 70 %, boîtier 50 % en charge.
        let d = [0x07, 0x19, 0x01, 0x0E, 0x20, 0x2B, 0x78, 0x45, 0x00];
        assert_eq!(super::parse(&d, 0x200E), Some([Some((80, false)), Some((70, false)), Some((50, true))]));
        // Gauche non principal : quartets inversés, valeur 15 = inconnue.
        let d = [0x07, 0x19, 0x01, 0x0E, 0x20, 0x0B, 0x8F, 0x2F, 0x00];
        assert_eq!(super::parse(&d, 0x200E), Some([Some((80, true)), None, None]));
        assert_eq!(super::parse(&d, 0x2014), None);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Model {
    /// AirPods 1re et 2e génération : tige longue.
    #[default]
    AirPods,
    /// AirPods 3 et 4 : tige courte, sans embout.
    AirPods3,
    /// AirPods Pro (1, 2, 3) : tige courte, embout silicone.
    Pro,
    /// AirPods Max : casque.
    Max,
}

impl Model {
    fn from_pid(pid: u16) -> Option<Self> {
        Some(match pid {
            0x2002 | 0x200F => Model::AirPods,
            0x2013 | 0x2019 | 0x201B => Model::AirPods3,
            0x200E | 0x2014 | 0x2024 | 0x2027 => Model::Pro,
            0x200A | 0x201F => Model::Max,
            _ => return None,
        })
    }
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct PodsInfo {
    pub found: bool,
    pub name: String,
    pub connected: bool,
    pub battery: Option<u8>,
    pub model: Model,
    /// Identifiant produit Apple, pour reconnaître les annonces BLE du même modèle.
    pub pid: u16,
}

const BATTERY: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";
const LAST_CONNECTED: &str = "{2BD67D8B-8BEB-48D5-87E0-6CDA3428040A} 11";
const NAME: &str = "System.ItemNameDisplay";
const CONTAINER: &str = "System.Devices.ContainerId";

fn props(keys: &[&str]) -> windows::core::Result<IIterable<HSTRING>> {
    let v: Vec<HSTRING> = keys.iter().map(|k| HSTRING::from(*k)).collect();
    v.try_into()
}

fn get<T: windows::core::RuntimeType + 'static>(map: &IMapView<HSTRING, IInspectable>, key: &str) -> Option<T> {
    map.Lookup(&HSTRING::from(key)).ok()?.cast::<IReference<T>>().ok()?.Value().ok()
}

fn find(aqs: &str, keys: &[&str]) -> windows::core::Result<Vec<(String, IMapView<HSTRING, IInspectable>)>> {
    let list = PnpObject::FindAllAsyncAqsFilter(PnpObjectType::Device, &props(keys)?, &HSTRING::from(aqs))?.get()?;
    (0..list.Size()?)
        .map(|i| {
            let n = list.GetAt(i)?;
            Ok((n.Id()?.to_string().to_uppercase(), n.Properties()?))
        })
        .collect()
}

/// `active` : conteneurs des sorties audio actives. `last_name` : derniers AirPods vus connectés.
pub fn query(active: &[GUID], last_name: &str) -> PodsInfo {
    let Ok(mut list) = candidates(active) else { return PodsInfo::default() };
    // Connectés d'abord, puis dernière connexion connue de Windows, puis mémoire de l'app.
    list.sort_by_key(|(info, seen)| (!info.connected, std::cmp::Reverse(*seen), info.name != last_name));
    list.into_iter().next().map(|(i, _)| i).unwrap_or_default()
}

fn candidates(active: &[GUID]) -> windows::core::Result<Vec<(PodsInfo, i64)>> {
    // 1. Appareils Apple dont l'identifiant produit est un modèle d'AirPods, par adresse MAC.
    let mut devices: BTreeMap<String, (Model, u16)> = BTreeMap::new();
    for (id, _) in find("System.Devices.DeviceInstanceId:~~\"VID&0001004C\"", &[])? {
        let Some(pos) = id.find("_PID&") else { continue };
        let Some(pid) = id.get(pos + 5..pos + 9).and_then(|h| u16::from_str_radix(h, 16).ok()) else { continue };
        let Some(model) = Model::from_pid(pid) else { continue };
        // …&0&74778676D299_C00000000 → 74778676D299
        let mac = id.rsplit('&').next().unwrap_or("").split('_').next().unwrap_or("").to_string();
        if mac.len() == 12 {
            devices.insert(mac, (model, pid));
        }
    }

    // 2. Pour chacun : nom, conteneur, batterie, dernière connexion.
    let mut out = Vec::new();
    for (mac, (model, pid)) in devices {
        let nodes = find(&format!("System.Devices.DeviceInstanceId:~~\"{mac}\""), &[NAME, CONTAINER, BATTERY, LAST_CONNECTED])?;
        let mut info = PodsInfo { found: true, model, pid, ..Default::default() };
        let mut seen = 0i64;
        for (id, p) in &nodes {
            if id.starts_with("BTHENUM\\DEV_") {
                if let Some(n) = get::<HSTRING>(p, NAME) {
                    info.name = n.to_string().trim().to_string();
                }
                if let Some(c) = get::<GUID>(p, CONTAINER) {
                    info.connected |= active.contains(&c);
                }
                if let Some(t) = get::<DateTime>(p, LAST_CONNECTED) {
                    seen = t.UniversalTime;
                }
            }
            if let Some(b) = get::<u8>(p, BATTERY) {
                info.battery = Some(info.battery.map_or(b, |x| x.max(b)).min(100));
            }
        }
        out.push((info, seen));
    }
    Ok(out)
}
