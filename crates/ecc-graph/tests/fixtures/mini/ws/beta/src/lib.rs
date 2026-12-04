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

pub trait Show {
    fn show(&self) -> u32;
}

pub struct C;

impl Show for C {
    fn show(&self) -> u32 {
        4
    }
}

pub static DYN: fn(&dyn alpha::Prices) -> u32 = alpha::dyn_total;

#[allow(unused_imports)]
pub(crate) use alpha::{
    dyn_total as _,
    B,
};

macro_rules! touch {
    ($e:expr) => {
        const _: () = {
            let _ = $e;
        };
    };
}

touch!(alpha::B);

pub fn never_called() -> u32 {
    never_called_private()
}

fn never_called_private() -> u32 {
    5
}

pub fn only_tested() -> u32 {
    two_deep() + 6
}

pub fn two_deep() -> u32 {
    0
}

pub fn main() {}

#[cfg(test)]
mod tests {
    #[test]
    fn only_tested_is_six() {
        assert_eq!(super::only_tested(), 6);
    }
}

pub(crate) fn crate_dead() -> u32 {
    9
}

mod nested {
    pub(super) fn super_dead() -> u32 {
        10
    }
}

fn lonely_private() -> u32 {
    11
}

pub fn base() -> u32 {
    12
}

pub mod split {
    pub fn helper() -> u32 {
        alpha::rate() + super::base()
    }
}

pub fn uses_split() -> u32 {
    split::helper()
}

impl alpha::Mark for alpha::Shown {}

pub mod splitter {
    #[allow(unused_imports)]
    use alpha::Gear;

    pub fn spin() -> u32 {
        alpha::rate() + Gear.teeth()
    }
}

#[allow(unused_imports)]
use splitter::spin as _;

pub mod tally {
    pub fn sum() -> u32 {
        alpha::tick()
    }
}

#[cfg(test)]
#[path = "check/tests.rs"]
mod check;

pub fn naps() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

pub fn waits() {
    naps();
}

pub fn opens(x: Option<u32>) -> u32 {
    x.unwrap()
}

pub fn ping() -> u32 {
    pong()
}

pub fn pong() -> u32 {
    ping()
}

pub fn halts() -> u32 {
    panic!("halt")
}
