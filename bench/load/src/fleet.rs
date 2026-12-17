//! The messages of an industrial fleet (S17 of docs/architecture/performance.md).
//!
//! For 20 sites, 100,000 devices that send each 10 s, 3,000 vehicles that send each second and 10 batches
//! each second from each site, the total is 13,200 messages each second. Of 66 messages, 50 come from
//! devices, 15 from vehicles and 1 is a batch of a site. These are assumptions, not field data.

use bytes::Bytes;

const SITES: u64 = 20;
const DEVICES: u64 = 100_000;
const VEHICLES: u64 = 3_000;
/// Different bodies of each kind: the same body each time would be too easy for the caches.
const BODIES: u64 = 64;
const METRICS: [(&str, &str, u64); 8] = [
    ("temperature", "C", 90),
    ("pressure", "bar", 12),
    ("vibration", "mm/s", 20),
    ("current", "A", 60),
    ("voltage", "V", 480),
    ("speed", "km/h", 130),
    ("fuel", "%", 100),
    ("humidity", "%", 100),
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Device,
    Vehicle,
    Site,
}

impl Kind {
    pub fn of(number: u64) -> Self {
        match number % 66 {
            0 => Kind::Site,
            n if n % 4 == 0 && n <= 60 => Kind::Vehicle,
            _ => Kind::Device,
        }
    }

    fn name(self) -> &'static str {
        ["device", "vehicle", "site"][self as usize]
    }

    /// The smallest and the largest number of values in one message.
    fn values(self) -> (u64, u64) {
        [(2, 60), (30, 120), (300, 3000)][self as usize]
    }
}

/// The kind and the name of the source of a message.
pub fn source(site: usize, number: u64) -> (&'static str, String) {
    let kind = Kind::of(number);
    let pick = mix(number ^ ((site as u64) << 40));
    let source = match kind {
        Kind::Device => format!("d{}", site as u64 * (DEVICES / SITES) + pick % (DEVICES / SITES)),
        Kind::Vehicle => format!("v{}", site as u64 * (VEHICLES / SITES) + pick % (VEHICLES / SITES)),
        Kind::Site => format!("s{site}"),
    };
    (kind.name(), source)
}

pub struct Fleet {
    bodies: [Vec<String>; 3],
}

impl Fleet {
    pub fn new() -> Self {
        Self {
            bodies: [Kind::Device, Kind::Vehicle, Kind::Site].map(|kind| (0..BODIES).map(|i| body(kind, i)).collect()),
        }
    }

    pub fn message(&self, site: usize, number: u64, id: &str) -> Bytes {
        let (kind, source) = source(site, number);
        let body = &self.bodies[Kind::of(number) as usize][(mix(number) % BODIES) as usize];
        format!(r#"{{"id":"{id}","kind":"{kind}","site":{site},"source":"{source}",{body}"#).into()
    }
}

/// The end of the JSON object, after the fields that change with each message.
fn body(kind: Kind, index: u64) -> String {
    let mut seed = mix(index + 1000 * kind as u64);
    let mut next = |limit: u64| {
        seed = mix(seed);
        seed % limit
    };
    let (min, max) = kind.values();
    // Spread over all the sizes, from the smallest to the largest.
    let count = min + (max - min) * index / (BODIES - 1);
    let mut text = String::new();
    if kind == Kind::Vehicle {
        text += &format!(
            r#""position":{{"lat":{}.{:06},"lon":{}.{:06},"heading":{}}},"driver":{{"name":"Zoé Müller","shift":"night"}},"#,
            43 + next(6),
            next(1_000_000),
            next(7),
            next(1_000_000),
            next(360)
        );
    }
    text += r#""values":["#;
    for i in 0..count {
        let (name, unit, limit) = METRICS[(i % METRICS.len() as u64) as usize];
        let comma = if i == 0 { "" } else { "," };
        text += &format!(
            r#"{comma}{{"name":"{name}","value":{}.{:02},"unit":"{unit}","ok":{}}}"#,
            next(limit),
            next(100),
            next(50) != 0
        );
    }
    text + "]}"
}

/// SplitMix64: the same load at each run.
fn mix(value: u64) -> u64 {
    let mut z = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_messages_are_json_with_the_mix_of_the_fleet() {
        let fleet = Fleet::new();
        let mut counts = [0; 3];
        let mut sizes = [(usize::MAX, 0); 3];
        for number in 0..6600 {
            let text = fleet.message(3, number, "p1:2:3:");
            let json: serde_json::Value = serde_json::from_slice(&text).unwrap();
            let kind = Kind::of(number);
            assert_eq!(json["kind"], kind.name());
            assert_eq!(json["id"], "p1:2:3:");
            counts[kind as usize] += 1;
            let size = &mut sizes[kind as usize];
            *size = (size.0.min(text.len()), size.1.max(text.len()));
        }
        assert_eq!(counts, [5000, 1500, 100]);
        println!("{sizes:?}");
        assert!(sizes[0].0 < 300 && sizes[0].1 > 3_000);
        assert!(sizes[2].0 < 25_000 && sizes[2].1 > 150_000);
    }
}
