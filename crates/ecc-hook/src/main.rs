fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    let args: Vec<String> = std::env::args().collect();
    std::process::exit(ecc_hook::dispatch::run_guarded(&args));
}
