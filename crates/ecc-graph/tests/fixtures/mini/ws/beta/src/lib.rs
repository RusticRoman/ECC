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
