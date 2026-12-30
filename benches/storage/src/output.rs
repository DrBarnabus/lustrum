use std::time::Duration;

use comfy_table::{CellAlignment, Table, presets::ASCII_MARKDOWN};

pub const TIMING_COLUMNS: [&str; 4] = ["Samples", "Median", "p95", "Longest"];

#[derive(Debug, Clone, Default)]
pub struct Timings(Vec<Duration>);

impl FromIterator<Duration> for Timings {
    fn from_iter<T: IntoIterator<Item = Duration>>(times: T) -> Self {
        let mut times: Vec<_> = times.into_iter().collect();
        times.sort_unstable();
        Self(times)
    }
}

impl Timings {
    pub fn add(&mut self, time: Duration) {
        let position = self.0.partition_point(|other| *other <= time);
        self.0.insert(position, time);
    }

    pub fn extend(&mut self, other: Self) {
        other.0.into_iter().for_each(|time| self.add(time));
    }

    pub fn iter(&self) -> impl Iterator<Item = Duration> {
        self.0.iter().copied()
    }

    pub fn count(&self) -> usize {
        self.0.len()
    }

    pub fn count_over(&self, limit: Duration) -> usize {
        self.count() - self.0.partition_point(|time| *time <= limit)
    }

    /// The smallest time that at least this share of the samples don't exceed.
    pub fn percentile(&self, percent: usize) -> Duration {
        let rank = (self.0.len() * percent).div_ceil(100);
        self.0.get(rank.saturating_sub(1)).copied().unwrap_or_default()
    }

    pub fn median(&self) -> Duration {
        let time = |index: usize| self.0.get(index).copied().unwrap_or_default();
        (time(self.count().saturating_sub(1) / 2) + time(self.count() / 2)) / 2
    }

    pub fn total(&self) -> Duration {
        self.0.iter().sum()
    }

    pub fn cells(&self) -> [String; 4] {
        if self.0.is_empty() {
            return ["0", "", "", ""].map(str::to_owned);
        }
        [
            self.count().to_string(),
            milliseconds(self.median()),
            milliseconds(self.percentile(95)),
            milliseconds(self.percentile(100)),
        ]
    }
}

#[derive(Debug, Clone, Default)]
pub struct Numbers(Vec<f64>);

impl FromIterator<f64> for Numbers {
    fn from_iter<T: IntoIterator<Item = f64>>(numbers: T) -> Self {
        let mut numbers: Vec<_> = numbers.into_iter().collect();
        numbers.sort_by(f64::total_cmp);
        Self(numbers)
    }
}

impl Numbers {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn median(&self) -> Option<f64> {
        let last = self.0.len().checked_sub(1)?;
        Some((self.0.get(last / 2)? + self.0.get(last.div_ceil(2))?) / 2.0)
    }

    pub fn cells(&self, decimals: usize) -> [String; 2] {
        let (Some(median), Some(smallest), Some(largest)) = (self.median(), self.0.first(), self.0.last()) else {
            return Default::default();
        };
        [
            format!("{median:.decimals$}"),
            format!("{smallest:.decimals$} to {largest:.decimals$}"),
        ]
    }
}

pub fn milliseconds(time: Duration) -> String {
    format!("{:.1}", time.as_secs_f64() * 1_000.0)
}

pub fn mebibytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / f64::from(1 << 20))
}

/// Every column after the first `names` holds numbers.
pub fn print_table(names: usize, header: &[&str], rows: impl IntoIterator<Item = Vec<String>>) {
    let mut table = Table::new();
    table.load_style(ASCII_MARKDOWN).set_header(header).add_rows(rows);
    for column in table.column_iter_mut().skip(names) {
        column.set_cell_alignment(CellAlignment::Right);
    }
    println!("{table}\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_summed_up_by_their_median_and_range() {
        for (numbers, median, range) in [
            (&[2.5][..], "2.5", "2.5 to 2.5"),
            (&[3.0, 1.0, 9.0], "3.0", "1.0 to 9.0"),
            (&[4.0, 1.0, 9.0, 2.0], "3.0", "1.0 to 9.0"),
            (&[], "", ""),
        ] {
            let numbers: Numbers = numbers.iter().copied().collect();
            assert_eq!(numbers.cells(1), [median, range]);
        }
    }
}
