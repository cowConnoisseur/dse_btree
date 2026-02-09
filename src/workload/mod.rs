use rand::rngs::StdRng;
use rand::{Rng, RngCore, SeedableRng};
use std::error::Error;
use std::fmt::{Display, Formatter};

#[derive(Debug, Clone)]
pub struct WorkloadConfig {
    pub seed: u64,
    pub key_count: usize,
    pub key_pattern: KeyPattern,
    pub value_pattern: ValuePattern,
}

impl Default for WorkloadConfig {
    fn default() -> Self {
        Self {
            seed: 7,
            key_count: 100_000,
            key_pattern: KeyPattern::RandomBytes {
                len: KeyLength::Fixed(32),
            },
            value_pattern: ValuePattern::RandomBytes {
                len: ValueLength::Fixed(64),
            },
        }
    }
}

impl WorkloadConfig {
    pub fn random_bytes(
        seed: u64,
        key_count: usize,
        key_len: KeyLength,
        value_pattern: ValuePattern,
    ) -> Self {
        Self {
            seed,
            key_count,
            key_pattern: KeyPattern::RandomBytes { len: key_len },
            value_pattern,
        }
    }

    pub fn prefix_grouped(
        seed: u64,
        key_count: usize,
        total_len: usize,
        prefix_len: usize,
        prefix_groups: usize,
        value_pattern: ValuePattern,
    ) -> Self {
        Self {
            seed,
            key_count,
            key_pattern: KeyPattern::PrefixGrouped {
                total_len,
                prefix_len,
                prefix_groups,
            },
            value_pattern,
        }
    }

    pub fn url_like(
        seed: u64,
        key_count: usize,
        url_cfg: UrlLikeConfig,
        value_pattern: ValuePattern,
    ) -> Self {
        Self {
            seed,
            key_count,
            key_pattern: KeyPattern::UrlLike(url_cfg),
            value_pattern,
        }
    }
}

#[derive(Debug, Clone)]
pub enum KeyPattern {
    RandomBytes {
        len: KeyLength,
    },
    PrefixGrouped {
        total_len: usize,
        prefix_len: usize,
        prefix_groups: usize,
    },
    UrlLike(UrlLikeConfig),
}

#[derive(Debug, Clone)]
pub enum KeyLength {
    Fixed(usize),
    Uniform { min: usize, max: usize },
}

#[derive(Debug, Clone)]
pub enum ValuePattern {
    RandomBytes { len: ValueLength },
    ConstantBytes { len: usize, byte: u8 },
}

#[derive(Debug, Clone)]
pub enum ValueLength {
    Fixed(usize),
    Uniform { min: usize, max: usize },
}

#[derive(Debug, Clone)]
pub struct UrlLikeConfig {
    pub min_path_segments: usize,
    pub max_path_segments: usize,
    pub min_segment_len: usize,
    pub max_segment_len: usize,
    pub include_query: bool,
}

impl Default for UrlLikeConfig {
    fn default() -> Self {
        Self {
            min_path_segments: 2,
            max_path_segments: 6,
            min_segment_len: 4,
            max_segment_len: 14,
            include_query: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Dataset {
    pub pairs: Vec<(Vec<u8>, Vec<u8>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkloadError {
    InvalidConfig(String),
}

impl Display for WorkloadError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            WorkloadError::InvalidConfig(msg) => write!(f, "invalid workload config: {msg}"),
        }
    }
}

impl Error for WorkloadError {}

pub fn generate_dataset(config: &WorkloadConfig) -> Result<Dataset, WorkloadError> {
    validate(config)?;

    let mut rng = StdRng::seed_from_u64(config.seed);
    let mut out = Vec::with_capacity(config.key_count);

    let prefixes = match &config.key_pattern {
        KeyPattern::PrefixGrouped {
            prefix_len,
            prefix_groups,
            ..
        } => Some(generate_prefixes(*prefix_len, *prefix_groups, &mut rng)),
        _ => None,
    };

    for i in 0..config.key_count {
        let key = match &config.key_pattern {
            KeyPattern::RandomBytes { len } => {
                let n = sample_length(len, &mut rng);
                random_bytes(n, &mut rng)
            }
            KeyPattern::PrefixGrouped {
                total_len,
                prefix_len,
                ..
            } => {
                let prefixes = prefixes.as_ref().expect("prefixes initialized");
                let group_idx = rng.gen_range(0..prefixes.len());
                let mut key = Vec::with_capacity(*total_len);
                key.extend_from_slice(&prefixes[group_idx]);
                let suffix_len = total_len - prefix_len;
                if suffix_len > 0 {
                    key.extend_from_slice(&random_bytes(suffix_len, &mut rng));
                }
                key
            }
            KeyPattern::UrlLike(url_cfg) => generate_url_key(i, url_cfg, &mut rng),
        };

        let value = generate_value(&config.value_pattern, &mut rng);
        out.push((key, value));
    }

    eprintln!("Generated dataset");
    dataset_stats(&out);
    Ok(Dataset { pairs: out })
}

fn validate(config: &WorkloadConfig) -> Result<(), WorkloadError> {
    if config.key_count == 0 {
        return Err(WorkloadError::InvalidConfig(
            "key_count must be > 0".to_string(),
        ));
    }

    match &config.key_pattern {
        KeyPattern::RandomBytes { len } => validate_key_length(len)?,
        KeyPattern::PrefixGrouped {
            total_len,
            prefix_len,
            prefix_groups,
        } => {
            if *total_len == 0 {
                return Err(WorkloadError::InvalidConfig(
                    "prefix-grouped total_len must be > 0".to_string(),
                ));
            }
            if *prefix_len > *total_len {
                return Err(WorkloadError::InvalidConfig(format!(
                    "prefix_len ({prefix_len}) must be <= total_len ({total_len})"
                )));
            }
            if *prefix_groups == 0 {
                return Err(WorkloadError::InvalidConfig(
                    "prefix_groups must be > 0".to_string(),
                ));
            }
        }
        KeyPattern::UrlLike(cfg) => {
            if cfg.min_path_segments > cfg.max_path_segments {
                return Err(WorkloadError::InvalidConfig(
                    "url min_path_segments must be <= max_path_segments".to_string(),
                ));
            }
            if cfg.min_segment_len == 0 {
                return Err(WorkloadError::InvalidConfig(
                    "url min_segment_len must be > 0".to_string(),
                ));
            }
            if cfg.min_segment_len > cfg.max_segment_len {
                return Err(WorkloadError::InvalidConfig(
                    "url min_segment_len must be <= max_segment_len".to_string(),
                ));
            }
        }
    }

    match &config.value_pattern {
        ValuePattern::RandomBytes { len } => validate_value_length(len)?,
        ValuePattern::ConstantBytes { len, .. } => {
            if *len == 0 {
                return Err(WorkloadError::InvalidConfig(
                    "constant value length must be > 0".to_string(),
                ));
            }
        }
    }

    Ok(())
}

fn validate_key_length(len: &KeyLength) -> Result<(), WorkloadError> {
    match len {
        KeyLength::Fixed(n) => {
            if *n == 0 {
                return Err(WorkloadError::InvalidConfig(
                    "key fixed length must be > 0".to_string(),
                ));
            }
        }
        KeyLength::Uniform { min, max } => {
            if *min == 0 {
                return Err(WorkloadError::InvalidConfig(
                    "key uniform min must be > 0".to_string(),
                ));
            }
            if *min > *max {
                return Err(WorkloadError::InvalidConfig(
                    "key uniform min must be <= max".to_string(),
                ));
            }
        }
    }
    Ok(())
}

fn validate_value_length(len: &ValueLength) -> Result<(), WorkloadError> {
    match len {
        ValueLength::Fixed(n) => {
            if *n == 0 {
                return Err(WorkloadError::InvalidConfig(
                    "value fixed length must be > 0".to_string(),
                ));
            }
        }
        ValueLength::Uniform { min, max } => {
            if *min == 0 {
                return Err(WorkloadError::InvalidConfig(
                    "value uniform min must be > 0".to_string(),
                ));
            }
            if *min > *max {
                return Err(WorkloadError::InvalidConfig(
                    "value uniform min must be <= max".to_string(),
                ));
            }
        }
    }
    Ok(())
}

fn sample_length(length: &KeyLength, rng: &mut StdRng) -> usize {
    match length {
        KeyLength::Fixed(n) => *n,
        KeyLength::Uniform { min, max } => rng.gen_range(*min..=*max),
    }
}

fn sample_value_length(length: &ValueLength, rng: &mut StdRng) -> usize {
    match length {
        ValueLength::Fixed(n) => *n,
        ValueLength::Uniform { min, max } => rng.gen_range(*min..=*max),
    }
}

fn random_bytes(len: usize, rng: &mut StdRng) -> Vec<u8> {
    let mut bytes = vec![0u8; len];
    rng.fill_bytes(&mut bytes);
    bytes
}

fn generate_prefixes(prefix_len: usize, prefix_groups: usize, rng: &mut StdRng) -> Vec<Vec<u8>> {
    let mut prefixes = Vec::with_capacity(prefix_groups);
    for _ in 0..prefix_groups {
        prefixes.push(random_bytes(prefix_len, rng));
    }
    prefixes
}

fn generate_value(pattern: &ValuePattern, rng: &mut StdRng) -> Vec<u8> {
    match pattern {
        ValuePattern::RandomBytes { len } => {
            let n = sample_value_length(len, rng);
            random_bytes(n, rng)
        }
        ValuePattern::ConstantBytes { len, byte } => vec![*byte; *len],
    }
}

fn generate_url_key(i: usize, cfg: &UrlLikeConfig, rng: &mut StdRng) -> Vec<u8> {
    const SCHEMES: [&str; 2] = ["https", "http"];
    const SUBDOMAINS: [&str; 8] = [
        "api", "app", "cdn", "data", "img", "service", "static", "www",
    ];
    const DOMAINS: [&str; 8] = [
        "example.com",
        "sample.org",
        "bench.io",
        "store.net",
        "media.dev",
        "alpha.local",
        "project.test",
        "db.systems",
    ];
    const SEGMENT_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789-_";

    let scheme = SCHEMES[rng.gen_range(0..SCHEMES.len())];
    let subdomain = SUBDOMAINS[rng.gen_range(0..SUBDOMAINS.len())];
    let domain = DOMAINS[rng.gen_range(0..DOMAINS.len())];

    let seg_count = rng.gen_range(cfg.min_path_segments..=cfg.max_path_segments);
    let mut s = format!("{scheme}://{subdomain}.{domain}");
    for _ in 0..seg_count {
        s.push('/');
        let seg_len = rng.gen_range(cfg.min_segment_len..=cfg.max_segment_len);
        for _ in 0..seg_len {
            let ch = SEGMENT_ALPHABET[rng.gen_range(0..SEGMENT_ALPHABET.len())] as char;
            s.push(ch);
        }
    }

    if cfg.include_query {
        let q = rng.gen_range(0..1_000_000u32);
        s.push_str(&format!("?id={i}&q={q:06}"));
    }

    s.into_bytes()
}

pub fn dataset_stats(pairs: &[(Vec<u8>, Vec<u8>)]) {
    let mut min_len = usize::MAX;
    let mut max_len = 0usize;
    let mut sum = 0usize;

    let mut set = std::collections::BTreeSet::new();
    let mut dups = 0usize;

    for (k, _) in pairs {
        min_len = min_len.min(k.len());
        max_len = max_len.max(k.len());
        sum += k.len();

        if !set.insert(k.clone()) {
            dups += 1;
        }
    }

    let avg = sum as f64 / pairs.len().max(1) as f64;
    eprintln!(
        "keys: n={} min_len={} avg_len={:.1} max_len={} duplicates={}",
        pairs.len(),
        min_len,
        avg,
        max_len,
        dups
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_bytes_fixed_len() {
        let config = WorkloadConfig {
            key_count: 1024,
            key_pattern: KeyPattern::RandomBytes {
                len: KeyLength::Fixed(8),
            },
            value_pattern: ValuePattern::ConstantBytes {
                len: 16,
                byte: 0xAB,
            },
            ..WorkloadConfig::default()
        };

        let ds = generate_dataset(&config).expect("dataset");
        assert_eq!(ds.pairs.len(), 1024);
        assert!(ds.pairs.iter().all(|(k, _)| k.len() == 8));
        assert!(ds.pairs.iter().all(|(_, v)| v.as_slice() == [0xAB; 16]));
    }

    #[test]
    fn prefix_grouped_uses_requested_prefix_length() {
        let config = WorkloadConfig {
            key_count: 256,
            key_pattern: KeyPattern::PrefixGrouped {
                total_len: 64,
                prefix_len: 16,
                prefix_groups: 32,
            },
            value_pattern: ValuePattern::RandomBytes {
                len: ValueLength::Fixed(32),
            },
            ..WorkloadConfig::default()
        };

        let ds = generate_dataset(&config).expect("dataset");
        assert!(ds.pairs.iter().all(|(k, _)| k.len() == 64));

        let mut prefixes = std::collections::HashSet::new();
        for (k, _) in &ds.pairs {
            prefixes.insert(k[..16].to_vec());
        }
        assert!(prefixes.len() <= 32);
    }

    #[test]
    fn url_like_has_scheme_separator() {
        let config = WorkloadConfig {
            key_count: 128,
            key_pattern: KeyPattern::UrlLike(UrlLikeConfig::default()),
            ..WorkloadConfig::default()
        };

        let ds = generate_dataset(&config).expect("dataset");
        for (k, _) in ds.pairs {
            assert!(k.starts_with(b"http://") || k.starts_with(b"https://"));
        }
    }
}
