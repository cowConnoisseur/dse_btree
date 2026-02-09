#![allow(dead_code)]

pub mod csv;

use btree::workload::{
    KeyLength, KeyPattern, UrlLikeConfig, ValueLength, ValuePattern, WorkloadConfig,
};

pub struct Profile {
    pub name: &'static str,
    pub config: WorkloadConfig,
}

pub fn bench_iterations(env_key: &str, default: usize) -> usize {
    std::env::var(env_key)
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(default)
}

pub fn micro_profiles(seed: u64) -> Vec<Profile> {
    vec![
        Profile {
            name: "random_len8",
            config: WorkloadConfig::random_bytes(
                seed,
                20_000,
                KeyLength::Fixed(8),
                ValuePattern::RandomBytes {
                    len: ValueLength::Fixed(64),
                },
            ),
        },
        Profile {
            name: "random_len32",
            config: WorkloadConfig::random_bytes(
                seed,
                20_000,
                KeyLength::Fixed(32),
                ValuePattern::RandomBytes {
                    len: ValueLength::Fixed(64),
                },
            ),
        },
        Profile {
            name: "random_len64",
            config: WorkloadConfig::random_bytes(
                seed,
                10_000,
                KeyLength::Fixed(64),
                ValuePattern::RandomBytes {
                    len: ValueLength::Fixed(64),
                },
            ),
        },
        prefix_profile("prefix64_p16", seed, 16),
        prefix_profile("prefix64_p32", seed, 32),
        Profile {
            name: "url_like",
            config: WorkloadConfig::url_like(
                seed,
                10_000,
                UrlLikeConfig::default(),
                ValuePattern::RandomBytes {
                    len: ValueLength::Fixed(64),
                },
            ),
        },
    ]
}

pub fn micro_profiles_experimental(seed: u64) -> Vec<Profile> {
    vec![
        Profile {
            name: "random_len8_to_128",
            config: WorkloadConfig::random_bytes(
                seed,
                800,
                KeyLength::Uniform { min: 8, max: 128 },
                ValuePattern::RandomBytes {
                    len: ValueLength::Fixed(64),
                },
            ),
        },
        prefix_profile("prefix64_p0", seed, 0),
        prefix_profile("prefix64_p8", seed, 8),
        prefix_profile("prefix64_p32", seed, 32),
    ]
}

pub fn macro_profiles() -> Vec<Profile> {
    vec![
        Profile {
            name: "random_len32",
            config: WorkloadConfig::random_bytes(
                112,
                1_000,
                KeyLength::Fixed(32),
                ValuePattern::ConstantBytes {
                    len: 64,
                    byte: 0x55,
                },
            ),
        },
        Profile {
            name: "prefix64_p16",
            config: WorkloadConfig {
                seed: 123,
                key_count: 1_000,
                key_pattern: KeyPattern::PrefixGrouped {
                    total_len: 64,
                    prefix_len: 16,
                    prefix_groups: 32,
                },
                value_pattern: ValuePattern::ConstantBytes {
                    len: 64,
                    byte: 0x55,
                },
            },
        },
        Profile {
            name: "url_like",
            config: WorkloadConfig::url_like(
                131,
                1_000,
                UrlLikeConfig::default(),
                ValuePattern::ConstantBytes {
                    len: 64,
                    byte: 0x55,
                },
            ),
        },
    ]
}

fn prefix_profile(name: &'static str, seed: u64, prefix_len: usize) -> Profile {
    Profile {
        name,
        config: WorkloadConfig {
            seed,
            key_count: 10_000,
            key_pattern: KeyPattern::PrefixGrouped {
                total_len: 64,
                prefix_len,
                prefix_groups: 32,
            },
            value_pattern: ValuePattern::RandomBytes {
                len: ValueLength::Fixed(64),
            },
        },
    }
}
