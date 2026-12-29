use jiff::ToSpan;
use lustrum_model::{Filter, Hour, Period, ProjectKey, Weekday};

/// What a mark of a chart stands for. An empty list is no condition, as in a [`Filter`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Slice {
    pub dates: Option<Period>,
    pub weekdays: Vec<Weekday>,
    pub hours: Vec<Hour>,
    pub projects: Vec<Option<ProjectKey>>,
    pub models: Vec<Option<String>>,
}

impl Slice {
    /// The filter narrowed to the slice, or `None` if nothing in the slice can pass it.
    pub fn within(&self, filter: &Filter) -> Option<Filter> {
        let mut dates = filter.dates;
        if let Some(Period { first, last }) = self.dates {
            let first = dates.first.map_or(first, |earliest| earliest.max(first));
            let last = dates.last.map_or(last, |latest| latest.min(last));
            let is_possible = first <= last && (filter.weekdays.is_empty() || has_any(first, last, &filter.weekdays));
            if !is_possible {
                return None;
            }
            dates.first = Some(first);
            dates.last = Some(last);
        }
        Some(Filter {
            dates,
            weekdays: common(&filter.weekdays, &self.weekdays)?,
            hours: common(&filter.hours, &self.hours)?,
            projects: common(&filter.projects, &self.projects)?,
            models: common(&filter.models, &self.models)?,
            ..filter.clone()
        })
    }
}

fn has_any(first: jiff::civil::Date, last: jiff::civil::Date, weekdays: &[Weekday]) -> bool {
    // Every weekday is among the first seven dates.
    let dates = (0..7).filter_map(|days| first.checked_add(days.days()).ok());
    dates.take_while(|date| *date <= last).any(|date| {
        let place = usize::from(date.weekday().to_monday_zero_offset().unsigned_abs());
        Weekday::ALL
            .get(place)
            .is_some_and(|weekday| weekdays.contains(weekday))
    })
}

fn common<T: Clone + PartialEq>(values: &[T], others: &[T]) -> Option<Vec<T>> {
    if values.is_empty() || others.is_empty() {
        return Some([values, others].concat());
    }
    let common: Vec<_> = values.iter().filter(|value| others.contains(value)).cloned().collect();
    (!common.is_empty()).then_some(common)
}

#[cfg(test)]
mod tests {
    use jiff::civil::{Date, date};
    use lustrum_model::DateRange;

    use super::*;

    const WEDNESDAY: Date = date(2026, 12, 23);

    fn hour(hour: u8) -> Hour {
        hour.try_into().unwrap()
    }

    fn on(first: Date, last: Date) -> Slice {
        Slice {
            dates: Some(Period { first, last }),
            ..Slice::default()
        }
    }

    fn everything() -> Filter {
        Filter::new("Europe/London", DateRange::default())
    }

    #[test]
    fn a_filter_keeps_what_the_slice_says_nothing_of() {
        let filter = Filter {
            models: vec![Some("opus".to_owned()), Some("sonnet".to_owned())],
            hours: vec![hour(14)],
            branches: vec![Some("main".to_owned())],
            ..everything()
        };
        assert_eq!(Slice::default().within(&filter), Some(filter.clone()));

        let slice = Slice {
            models: vec![Some("opus".to_owned())],
            ..on(WEDNESDAY, WEDNESDAY)
        };
        let expected = Filter {
            dates: DateRange {
                first: Some(WEDNESDAY),
                last: Some(WEDNESDAY),
            },
            models: vec![Some("opus".to_owned())],
            ..filter.clone()
        };
        assert_eq!(slice.within(&filter), Some(expected));
    }

    #[test]
    fn what_the_filter_leaves_out_is_not_let_in_by_a_slice() {
        let tuesday_afternoon = Filter {
            weekdays: vec![Weekday::Tuesday],
            hours: vec![hour(14)],
            ..everything()
        };
        let cell = |weekday, at| Slice {
            weekdays: vec![weekday],
            hours: vec![hour(at)],
            ..Slice::default()
        };
        assert_eq!(cell(Weekday::Monday, 3).within(&tuesday_afternoon), None);
        assert_eq!(cell(Weekday::Tuesday, 3).within(&tuesday_afternoon), None);
        assert_eq!(
            cell(Weekday::Tuesday, 14).within(&tuesday_afternoon),
            Some(tuesday_afternoon)
        );

        let of_a_model = Filter {
            models: vec![Some("opus".to_owned())],
            ..everything()
        };
        let unknown = Slice {
            models: vec![None],
            ..Slice::default()
        };
        assert_eq!(unknown.within(&of_a_model), None);
        let several = Slice {
            models: vec![None, Some("opus".to_owned())],
            ..Slice::default()
        };
        assert_eq!(several.within(&of_a_model), Some(of_a_model));
    }

    #[test]
    fn dates_outside_the_filter_or_without_its_weekdays_are_impossible() {
        let filter = Filter {
            dates: DateRange {
                first: Some(date(2026, 12, 21)),
                last: None,
            },
            weekdays: vec![Weekday::Tuesday],
            ..everything()
        };
        assert_eq!(on(WEDNESDAY, WEDNESDAY).within(&filter), None);
        assert_eq!(on(date(2026, 12, 8), date(2026, 12, 15)).within(&filter), None);
        assert!(on(date(2026, 12, 22), date(2026, 12, 22)).within(&filter).is_some());
        let clipped = on(date(2026, 12, 14), date(2026, 12, 27)).within(&filter).unwrap();
        assert_eq!(clipped.dates.first, Some(date(2026, 12, 21)));
        assert_eq!(clipped.dates.last, Some(date(2026, 12, 27)));
    }
}
