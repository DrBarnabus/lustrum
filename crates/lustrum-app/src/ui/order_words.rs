use lustrum_model::Direction;

/// How the order of a column is said, by what is in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderWords {
    Names,
    Amounts,
    Durations,
    Times,
}

impl OrderWords {
    pub fn of(self, direction: Direction) -> &'static str {
        match (self, direction) {
            (Self::Names, Direction::Ascending) => "A to Z",
            (Self::Names, Direction::Descending) => "Z to A",
            (Self::Amounts, Direction::Ascending) => "lowest first",
            (Self::Amounts, Direction::Descending) => "highest first",
            (Self::Durations, Direction::Ascending) => "shortest first",
            (Self::Durations, Direction::Descending) => "longest first",
            (Self::Times, Direction::Ascending) => "earliest first",
            (Self::Times, Direction::Descending) => "latest first",
        }
    }
}
