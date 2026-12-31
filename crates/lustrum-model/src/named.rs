/// For an enum that derives `IntoStaticStr` and `VariantArray`, and that is stored and serialised by the same names.
macro_rules! named {
    ($($type:ty),*) => {$(
        impl $type {
            pub const ALL: &[Self] = <Self as strum::VariantArray>::VARIANTS;

            pub fn name(self) -> &'static str {
                self.into()
            }

            pub fn from_name(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|value| value.name() == name)
            }
        }
    )*};
}

pub(crate) use named;

#[cfg(test)]
mod tests {
    use serde::Serialize;

    use crate::{
        ConfigurationProblemKind, ConfigurationWarningKind, LiveState, ModelCallKind, Outcome, PriceCheckProblem,
        PriceOrigin, RequestPurpose, Rule, SourceMode, SourceState, StartedBy, StoringFailureReason, ToolKind,
        UnreadableError, UpdateCheckProblem, WaitingReason,
    };

    fn assert_serialised_by_name<T: Copy + Serialize>(all: &[T], name: fn(T) -> &'static str) {
        for &value in all {
            assert_eq!(serde_json::to_value(value).unwrap(), name(value));
        }
    }

    #[test]
    fn a_value_is_found_by_its_name_and_no_other() {
        for &outcome in Outcome::ALL {
            assert_eq!(Outcome::from_name(outcome.name()), Some(outcome));
        }
        assert_eq!(Outcome::from_name("Failed"), None);
    }

    #[test]
    fn named_values_are_serialised_by_name() {
        assert_serialised_by_name(ConfigurationProblemKind::ALL, ConfigurationProblemKind::name);
        assert_serialised_by_name(ConfigurationWarningKind::ALL, ConfigurationWarningKind::name);
        assert_serialised_by_name(WaitingReason::ALL, WaitingReason::name);
        assert_serialised_by_name(LiveState::ALL, LiveState::name);
        assert_serialised_by_name(ModelCallKind::ALL, ModelCallKind::name);
        assert_serialised_by_name(Outcome::ALL, Outcome::name);
        assert_serialised_by_name(PriceCheckProblem::ALL, PriceCheckProblem::name);
        assert_serialised_by_name(PriceOrigin::ALL, PriceOrigin::name);
        assert_serialised_by_name(RequestPurpose::ALL, RequestPurpose::name);
        assert_serialised_by_name(Rule::ALL, Rule::name);
        assert_serialised_by_name(SourceMode::ALL, SourceMode::name);
        assert_serialised_by_name(SourceState::ALL, SourceState::name);
        assert_serialised_by_name(StartedBy::ALL, StartedBy::name);
        assert_serialised_by_name(StoringFailureReason::ALL, StoringFailureReason::name);
        assert_serialised_by_name(ToolKind::ALL, ToolKind::name);
        assert_serialised_by_name(UnreadableError::ALL, UnreadableError::name);
        assert_serialised_by_name(UpdateCheckProblem::ALL, UpdateCheckProblem::name);
    }
}
