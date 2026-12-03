use alpha::Prices;

pub fn session_items() -> u32 {
    alpha::session_items()
}

pub fn outer() -> u32 {
    fn inner() -> u32 {
        alpha::total(&alpha::A)
    }
    let f = || alpha::A.cost();
    inner() + f()
}
