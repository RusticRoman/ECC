fn main() {
    let args: Vec<String> = std::env::args().collect();
    std::process::exit(ecc_hook::dispatch::run(&args));
}
