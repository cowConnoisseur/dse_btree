use std::sync::OnceLock;

static BENCH_TRACE_ENABLED: OnceLock<bool> = OnceLock::new();

pub(crate) fn enabled() -> bool {
    *BENCH_TRACE_ENABLED.get_or_init(|| {
        std::env::var("BTREE_BENCH_TRACE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    })
}

pub(crate) fn log(message: &str) {
    if enabled() {
        eprintln!("[btree-trace] {message}");
    }
}
