use std::rc::Rc;

use lustrum_model::{Cost, Group, ProjectKey};

use crate::timeline::ModelColours;

const COLOURS: usize = 7;

/// Which models and projects have one of the seven colours of data.
///
/// To be kept with what the person chose, not with the dates that follow from it. Every answer renews it. One for another
/// choice begins with the default, but only when it arrives, because the earlier charts are shown until then.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColourPlaces {
    models: Vec<String>,
    projects: Vec<ProjectKey>,
}

impl ColourPlaces {
    /// Takes every row of an answer, also without a known price, and the highest cost first. Whoever has a colour only
    /// loses it to a newcomer with a price, if none is free and it has gone or has no price itself.
    pub fn renew(&mut self, shown: impl IntoIterator<Item = (Group, Cost)>) {
        let mut models = Vec::new();
        let mut projects = Vec::new();
        for (group, cost) in shown {
            let has_price = cost.nanodollars.is_some();
            match group {
                Group::Model(Some(model)) => models.push((model, has_price)),
                Group::Project(Some(project))
                | Group::Branch {
                    project: Some(project), ..
                } => {
                    let key = ProjectKey {
                        root_path: project.root_path,
                        host: project.host,
                    };
                    projects.push((key, has_price));
                }
                _ => {}
            }
        }
        give(&mut self.models, models);
        give(&mut self.projects, projects);
    }

    /// Counted from 0. `None` stands for grey.
    pub fn of(&self, group: &Group) -> Option<usize> {
        match group {
            Group::Model(Some(model)) => self.models.iter().position(|owner| owner == model),
            Group::Project(Some(project)) => self
                .projects
                .iter()
                .position(|owner| (&owner.root_path, &owner.host) == (&project.root_path, &project.host)),
            _ => None,
        }
    }

    /// It doesn't follow later changes.
    pub fn of_models(&self) -> ModelColours {
        let models = self.models.clone();
        Rc::new(move |model| models.iter().position(|owner| owner == model))
    }
}

fn give<T: PartialEq>(owners: &mut Vec<T>, shown: Vec<(T, bool)>) {
    let price_of = |owner: &T| {
        shown
            .iter()
            .find(|(name, _)| name == owner)
            .map(|(_, has_price)| *has_price)
    };
    let places_of = |price| {
        let places = owners.iter().enumerate();
        places.filter_map(move |(place, owner)| (price_of(owner) == price).then_some(place))
    };
    let gone = places_of(None);
    let without_price = places_of(Some(false));
    let mut replaceable = gone.chain(without_price).collect::<Vec<_>>().into_iter();
    for (name, _) in shown.into_iter().filter(|(_, has_price)| *has_price) {
        if owners.contains(&name) {
            continue;
        }
        if owners.len() < COLOURS {
            owners.push(name);
        } else if let Some(owner) = replaceable.next().and_then(|place| owners.get_mut(place)) {
            *owner = name;
        }
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::Project;
    use proptest::prelude::*;

    use super::*;

    const UNPRICED: Cost = Cost {
        nanodollars: None,
        unpriced_tokens: 5000,
    };
    const SEVEN: [&str; 7] = ["a", "b", "c", "d", "e", "f", "g"];

    fn model(name: &str) -> Group {
        Group::Model(Some(name.to_owned()))
    }

    fn project(name: &str, host: Option<&str>) -> Project {
        Project {
            root_path: format!("/home/sam/{name}"),
            host: host.map(str::to_owned),
            display_name: name.to_owned(),
        }
    }

    fn models(names: &[&str]) -> Vec<(Group, Cost)> {
        names.iter().map(|name| (model(name), Cost::ZERO)).collect()
    }

    fn afresh(shown: Vec<(Group, Cost)>) -> ColourPlaces {
        let mut places = ColourPlaces::default();
        places.renew(shown);
        places
    }

    #[test]
    fn the_first_seven_have_the_colours_in_order() {
        let places = afresh(models(&["h", "g", "f", "e", "d", "c", "b", "a"]));
        assert_eq!(places.of(&model("h")), Some(0));
        assert_eq!(places.of(&model("b")), Some(6));
        assert_eq!(places.of(&model("a")), None);
    }

    #[test]
    fn whoever_has_a_colour_keeps_it_and_a_newcomer_takes_a_free_one() {
        let mut places = afresh(models(&["opus", "haiku"]));
        places.renew(models(&["sonnet", "haiku", "opus"]));
        let of = ["opus", "haiku", "sonnet"].map(|name| places.of(&model(name)));
        assert_eq!(of, [Some(0), Some(1), Some(2)]);
    }

    #[test]
    fn a_newcomer_takes_the_colour_of_somebody_who_has_gone_only_if_none_is_free() {
        let mut places = afresh(models(&SEVEN));
        places.renew(models(&["new", "a", "b", "c", "d", "e", "f", "g"]));
        assert_eq!(places.of(&model("new")), None);

        places.renew(models(&["new", "newer", "a", "b", "d", "e", "f", "g"]));
        assert_eq!(places.of(&model("new")), Some(2));
        assert_eq!(places.of(&model("newer")), None);
        assert_eq!(places.of(&model("g")), Some(6));

        let mut places = afresh(models(&["a", "b"]));
        places.renew(models(&["c", "b"]));
        let of = ["a", "b", "c"].map(|name| places.of(&model(name)));
        assert_eq!(of, [Some(0), Some(1), Some(2)]);
    }

    #[test]
    fn whoever_is_unknown_or_has_no_known_price_takes_none() {
        let mut places = afresh(vec![
            (Group::Model(None), Cost::ZERO),
            (Group::Project(None), Cost::ZERO),
            (Group::MainThread, Cost::ZERO),
            (model("unlisted"), UNPRICED),
            (model("opus"), Cost::ZERO),
        ]);
        let groups = [
            Group::Model(None),
            Group::Project(None),
            Group::MainThread,
            model("unlisted"),
        ];
        assert_eq!(groups.map(|group| places.of(&group)), [None; 4]);
        assert_eq!(places.of(&model("opus")), Some(0));

        places.renew([(model("opus"), UNPRICED)]);
        assert_eq!(places.of(&model("opus")), Some(0));
    }

    #[test]
    fn whoever_has_no_price_any_more_makes_room_for_a_newcomer_after_those_who_have_gone() {
        let mut places = afresh(models(&SEVEN));
        let mut shown = models(&["new", "newer", "newest", "c", "d", "e", "f", "g"]);
        shown.push((model("a"), UNPRICED));
        places.renew(shown);
        let of = ["new", "newer", "newest", "a", "c"].map(|name| places.of(&model(name)));
        assert_eq!(of, [Some(1), Some(0), None, None, Some(2)]);
    }

    #[test]
    fn branches_count_for_their_project_and_have_no_colour() {
        let branch = |name: &str| Group::Branch {
            project: Some(project("tidewater", None)),
            branch: Some(name.to_owned()),
        };
        let tidewater = Group::Project(Some(project("tidewater", None)));
        let lantern = Group::Project(Some(project("lantern-api", None)));
        let mut places = afresh(vec![(lantern.clone(), Cost::ZERO), (tidewater.clone(), Cost::ZERO)]);
        places.renew([(branch("main"), Cost::ZERO), (branch("tides"), Cost::ZERO)]);
        assert_eq!((places.of(&tidewater), places.of(&branch("main"))), (Some(1), None));

        let only = afresh(vec![(branch("main"), Cost::ZERO), (branch("tides"), Cost::ZERO)]);
        assert_eq!(only.of(&tidewater), Some(0));
        assert_eq!(only.projects.len(), 1);
    }

    #[test]
    fn models_and_projects_have_seven_each() {
        let mut shown = models(&SEVEN);
        shown.push((Group::Project(Some(project("tidewater", None))), Cost::ZERO));
        let places = afresh(shown);
        assert_eq!(places.of(&Group::Project(Some(project("tidewater", None)))), Some(0));
        let elsewhere = project("tidewater", Some("buoy"));
        assert_eq!(places.of(&Group::Project(Some(elsewhere))), None);
        let of_models = places.of_models();
        assert_eq!((of_models("g"), of_models("other")), (Some(6), None));
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn nobody_who_is_still_shown_changes_colour_and_none_is_left_over(
            rounds in prop::collection::vec(prop::collection::vec(0_u8..14, 0..14), 1..8)
        ) {
            let mut places = ColourPlaces::default();
            for round in rounds {
                let shown: Vec<_> = round.iter().map(|name| (model(&name.to_string()), Cost::ZERO)).collect();
                let before = places.clone();
                places.renew(shown.clone());
                prop_assert!(places.models.len() <= COLOURS);
                for (place, owner) in places.models.iter().enumerate() {
                    prop_assert_eq!(places.of(&model(owner)), Some(place));
                }
                let of = |group: &Group| places.of(group);
                for (group, _) in &shown {
                    if let Some(place) = before.of(group) {
                        prop_assert_eq!(of(group), Some(place));
                    }
                }
                if shown.iter().any(|(group, _)| of(group).is_none()) {
                    let is_shown = |owner: &String| shown.iter().any(|(group, _)| *group == model(owner));
                    prop_assert!(places.models.len() == COLOURS && places.models.iter().all(is_shown));
                }
            }
        }
    }
}
