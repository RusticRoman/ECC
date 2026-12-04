pub trait Prices {
    fn cost(&self) -> u32;
}

pub struct A;
pub struct B;

impl Prices for A {
    fn cost(&self) -> u32 {
        1
    }
}

impl Prices for B {
    fn cost(&self) -> u32 {
        2
    }
}

pub fn total<P: Prices>(p: &P) -> u32 {
    p.cost()
}

pub fn dyn_total(p: &dyn Prices) -> u32 {
    p.cost()
}

pub fn session_items() -> u32 {
    3
}

pub struct Config {
    pub a: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config { a: 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_of_a() {
        assert_eq!(total(&A), 1);
    }
}

pub mod show {
    pub trait Show {
        fn show(&self) -> u32;
    }
}

pub struct Wrap<T>(pub T);

impl<T: Prices> show::Show for Wrap<T> {
    fn show(&self) -> u32 {
        self.0.cost()
    }
}

impl std::fmt::Display for A {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "A")
    }
}

pub fn rate() -> u32 {
    13
}

pub struct Shown;

pub trait Mark {}

pub struct Raw;

unsafe impl Send for Raw {}

pub struct Lazy<F>(pub F);

impl<F: Fn() -> u32> Mark for Lazy<F> {}

pub struct Qual;

impl Mark for crate::Qual {}

pub struct Multi;

impl Mark
    for Multi
{
}

pub struct Commented;

impl Mark for Commented {} // for Other

pub fn tick() -> u32 {
    3
}

pub struct Gear;

impl Gear {
    pub fn teeth(&self) -> u32 {
        0
    }
}
