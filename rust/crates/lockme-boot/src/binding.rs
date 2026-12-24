//! Strict reader for the existing binary JSON binding. Never serialize a target.
use lockme_core::Policy;
use serde::Deserialize;

pub const MAX_BINDING: usize = 4092;
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Binding {
    ids: Vec<String>,
    rules: Rules,
    enrollment: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Rules {
    leave_seconds: u32,
    threshold: i16,
    weak_threshold: i16,
    hits: usize,
    window_seconds: u32,
    unlock_seconds: u32,
}

fn hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N
        || !s
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())
    {
        return None;
    }
    let mut result = [0; N];
    for (i, out) in result.iter_mut().enumerate() {
        *out = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(result)
}

#[derive(Clone, Copy)]
pub struct Enrollment(pub(super) [u8; 16]);

pub struct Target {
    pub ids: Vec<[u8; 32]>,
    pub rules: Policy,
    pub enrollment: Option<Enrollment>,
}

impl Target {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_BINDING {
            return None;
        }
        let config: Binding = serde_json::from_slice(bytes).ok()?;
        let r = config.rules;
        if !(1..=5).contains(&r.hits) {
            return None;
        }
        let mut ids = Vec::with_capacity(config.ids.len());
        for id in config.ids {
            let digest = hex::<32>(&id)?;
            if ids.contains(&digest) {
                return None;
            }
            ids.push(digest);
        }
        let enrollment = match config.enrollment {
            Some(id) => Some(Enrollment(hex::<16>(&id)?)),
            None => None,
        };
        let target = Self {
            ids,
            enrollment,
            rules: Policy {
                leave_s: r.leave_seconds,
                threshold: r.threshold,
                weak_threshold: r.weak_threshold,
                hits: r.hits.max(2),
                window_s: r.window_seconds,
                unlock_s: r.unlock_seconds,
            },
        };
        target.valid().then_some(target)
    }

    fn valid(&self) -> bool {
        let r = &self.rules;
        (1..=8).contains(&self.ids.len())
            && self.enrollment.is_none_or(|id| id.0 != [0; 16])
            && (5..=60).contains(&r.leave_s)
            && (-95..=-40).contains(&r.threshold)
            && (-100..=-50).contains(&r.weak_threshold)
            && (6..=30).contains(&r.window_s)
            && r.unlock_s <= 5
            && r.threshold >= r.weak_threshold + 5
    }
}
