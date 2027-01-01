macro_rules! tests {
    ($($(#[$attribute:meta])* $name:ident),* $(,)?) => {
        fn tests() -> Vec<libtest_mimic::Trial> {
            vec![$($(#[$attribute])* libtest_mimic::Trial::test(stringify!($name), || {
                $name();
                Ok(())
            })),*]
        }
    };
}
