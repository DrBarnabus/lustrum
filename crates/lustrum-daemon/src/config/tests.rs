use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

use lustrum_guide::GUIDE;
use lustrum_model::{LongContext, SourceMode, TokenRates};
use serde_json::Value;
use strum::VariantArray;

use super::*;

#[cfg(windows)]
const HOME: &str = r"C:\Users\sam";
#[cfg(not(windows))]
const HOME: &str = "/home/sam";

fn at_home(folder: &str) -> String {
    let path = Path::new(HOME).join(folder);
    path.to_str().unwrap().to_owned()
}

fn surroundings() -> Surroundings {
    Surroundings {
        home: Some(HOME.into()),
        default_source: at_home(".claude").into(),
    }
}

fn parse(text: &str) -> Result<Config, ConfigError> {
    Config::parse(text, &surroundings(), &[])
}

#[track_caller]
fn refusal(text: &str) -> String {
    parse(text).unwrap_err().to_string()
}

fn names_and_paths(config: &Config) -> Vec<(&str, &str)> {
    let sources = config.sources.iter();
    sources
        .map(|source| (source.name.as_str(), source.path.as_str()))
        .collect()
}

fn source(name: &str, path: &str) -> String {
    format!("[[source]]\nname = '{name}'\npath = '{path}'\n")
}

/// 1 December 2026 at 00:00 UTC.
const DECEMBER: i64 = 1_796_083_200_000;

#[test]
fn the_documented_example_is_understood() {
    let config = parse(&format!(
        r#"
        [[source]]
        name = "windows"
        path = "~/.claude"

        [[source]]
        name = "wsl"
        path = '{}'
        mode = "poll"

        [prices]
        auto_update = true

        [prices.models."claude-example"]
        input = 5.0      # dollars per million tokens
        output = 25.0
        from = 2026-12-01   # optional; without it, applies to all dates
        "#,
        at_home("elsewhere")
    ))
    .unwrap();

    assert_eq!(
        names_and_paths(&config),
        [
            ("windows", at_home(".claude").as_str()),
            ("wsl", at_home("elsewhere").as_str())
        ]
    );
    assert!(config.auto_update_prices);
    let modes: Vec<_> = config.sources.iter().map(|source| source.mode).collect();
    assert_eq!(modes, [SourceMode::Auto, SourceMode::Poll]);
    let [price] = &config.price_overrides[..] else {
        panic!("{:?}", config.price_overrides);
    };
    assert_eq!((price.model.as_str(), price.starts_at), ("claude-example", DECEMBER));
    assert_eq!(
        price.rates,
        TokenRates {
            input: 5_000_000_000,
            output: 25_000_000_000,
            cache_read: None,
            cache_write_5m: None,
            cache_write_1h: None,
        }
    );
    let warnings: Vec<_> = config.warnings.iter().map(ToString::to_string).collect();
    assert_eq!(
        warnings,
        [
            "the price of claude-example in config.toml from 2026-12-01 doesn't say what these cost, so calls that need \
          them are left unpriced: cache_read, cache_write_5m, cache_write_1h, web_search"
        ]
    );
}

#[test]
fn without_sources_the_users_own_folder_is_collected() {
    for text in ["", "[prices.models]"] {
        let config = parse(text).unwrap();
        assert_eq!(names_and_paths(&config), [("default", at_home(".claude").as_str())]);
        assert_eq!((config.price_overrides, config.warnings), (vec![], vec![]));
        assert!(!config.auto_update_prices);
        assert!(config.check_updates);
    }

    let elsewhere = Surroundings {
        default_source: at_home("elsewhere").into(),
        ..surroundings()
    };
    let config = Config::parse("", &elsewhere, &[]).unwrap();
    assert_eq!(names_and_paths(&config), [("default", at_home("elsewhere").as_str())]);
    let config = Config::parse(&source("own", "~/.claude"), &elsewhere, &[]).unwrap();
    assert_eq!(names_and_paths(&config), [("own", at_home(".claude").as_str())]);

    assert_eq!(parse("source = []").unwrap().sources, []);
    assert_eq!(parse("\u{feff}source = []").unwrap().sources, []);
}

#[test]
fn looking_for_newer_releases_is_on_unless_it_is_turned_off() {
    for (text, expected) in [
        ("[updates]", true),
        ("[updates]\ncheck = true", true),
        ("[updates]\ncheck = false", false),
    ] {
        let config = parse(text).unwrap();
        assert_eq!((config.check_updates, config.warnings), (expected, vec![]), "{text}");
        assert_eq!(names_and_paths(&parse(text).unwrap()).len(), 1);
    }
    assert!(parse("[updates]\ncheck = \"no\"").is_err());
}

#[test]
fn a_missing_file_means_the_defaults_and_an_unreadable_one_does_not() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("config.toml");
    assert_eq!(Config::read(&file, Path::new(HOME)).unwrap().sources.len(), 1);

    fs::write(&file, b"# \xFF").unwrap();
    assert!(matches!(
        Config::read(&file, Path::new(HOME)),
        Err(ConfigError::Unreadable(_))
    ));
    // A comment of just the most that a file can have, and then one byte more.
    let largest = "#".repeat(1024 * 1024);
    fs::write(&file, &largest).unwrap();
    assert!(Config::read(&file, Path::new(HOME)).is_ok());
    fs::write(&file, largest + "#").unwrap();
    assert_eq!(
        Config::read(&file, Path::new(HOME)).unwrap_err().to_string(),
        "config.toml can't be read: it is larger than 1MB"
    );
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(matches!(
        Config::read(&file, Path::new(HOME)),
        Err(ConfigError::Unreadable(_))
    ));
}

#[test]
fn a_tilde_stands_for_the_home_folder_only_at_the_start() {
    for (path, expected) in [
        ("~", HOME.to_owned()),
        ("~/", HOME.to_owned()),
        ("~/.claude/", at_home(".claude")),
        (
            "~//a/./b",
            at_home("a").to_owned() + std::path::MAIN_SEPARATOR_STR + "b",
        ),
        (&at_home("~"), at_home("~")),
    ] {
        let config = parse(&source("home", path)).unwrap();
        assert_eq!(config.sources[0].path, expected, "{path}");
    }
    for path in [".claude", "~sam/.claude", "./~/.claude"] {
        assert_eq!(
            refusal(&source("home", path)),
            r#"the path of the source "home" must be absolute, or start with ~/"#
        );
    }
    let nowhere = Surroundings {
        home: None,
        ..surroundings()
    };
    assert!(matches!(
        Config::parse(&source("home", "~/.claude"), &nowhere, &[]),
        Err(ConfigError::HomeUnknown)
    ));
}

#[test]
fn unknown_keys_are_named_and_have_no_effect() {
    let config = parse(
        r#"
        colour = "green"
        [[source]]
        name = "home"
        path = "~/.claude"
        pth = 1
        [prices]
        auto_updates = true
        [prices.models.pear]
        input = 1
        output = 2
        cache_read = 0
        cache_write_5m = 1.25
        cache_write_1h = 2
        web_search = 0.01
        inptu = 3
        [[prices.models.plum]]
        input = 1
        output = 2
        cache_read = 0.1
        cache_write_5m = 1.25
        cache_write_1h = 2
        web_search = 0.01
        until = 2027-01-01
        "#,
    )
    .unwrap();

    let expected = [
        ("colour", 2),
        ("prices.auto_updates", 8),
        ("prices.models.pear.inptu", 16),
        ("prices.models.plum.0.until", 24),
        ("source.0.pth", 6),
    ];
    for (name, line) in expected {
        let text = format!("config.toml has a key that isn't known and has no effect at line {line}, column 9");
        let found = config.warnings.iter().find(|warning| warning.to_string() == text);
        assert_eq!(found.unwrap().in_full(), format!("{text}: {name}"));
    }
    assert_eq!(config.warnings.len(), expected.len());
    assert!(!config.auto_update_prices);
    assert_eq!(config.sources.len(), 1);
    let pear = &config.price_overrides[0];
    assert_eq!(pear.starts_at, 0);
    assert_eq!(pear.rates.cache_read, Some(0));
    assert_eq!(pear.rates.cache_write_5m, Some(1_250_000_000));
    assert_eq!(pear.web_search_nanodollars, Some(10_000_000));
}

#[test]
fn what_cannot_be_understood_is_refused_with_its_place_and_without_being_quoted() {
    for (text, message) in [
        (
            "[[source]]\nname = \"home\"\npath = \"C:\\Users\\secret\"\n",
            "config.toml can't be understood at line 3, column 13: ",
        ),
        (
            "[[source]]\nname = \"home\"\nname = \"secret\"\n",
            "config.toml can't be understood at line 3, column 1: duplicate key",
        ),
        (
            "[prices.models.pear]\n[prices.models.pear]\n",
            "config.toml can't be understood at line 2, column 16: duplicate key",
        ),
        (
            "[[source]\nsecret",
            "config.toml can't be understood at line 1, column 10: ",
        ),
        (
            "source = \"secret\"",
            "config.toml has a value of the wrong type at line 1, column 10",
        ),
        (
            "[source]\npath = \"secret\"",
            "config.toml has a value of the wrong type at line 1, column 1",
        ),
        (
            "[prices]\nauto_update = \"secret\"",
            "config.toml has a value of the wrong type at line 2, column 15",
        ),
        (
            "[prices.models]\npear = \"secret\"",
            "config.toml has a value of the wrong type at line 2, column 8",
        ),
        (
            "[prices.models]\npear = { input = \"secret\" }",
            "config.toml has a value of the wrong type at line 2, column 18",
        ),
        (
            "[prices.models]\npear = [{ input = 1, output = 2, from = \"secret\" }]",
            "config.toml has a value of the wrong type at line 2, column 41",
        ),
    ] {
        let refusal = refusal(text);
        assert!(refusal.starts_with(message), "{refusal}");
        assert!(!refusal.contains("secret"), "{refusal}");
    }
}

#[test]
fn a_source_without_a_usable_name_path_or_mode_is_refused() {
    for (text, message) in [
        ("[[source]]\npath = '~/a'", "source 1 in config.toml has no name"),
        (
            "[[source]]\nname = 'home'\npath = '~/a'\n[[source]]\nname = ' '\npath = '~/b'",
            "source 2 in config.toml has no name",
        ),
        (
            "[[source]]\nname = 'home'",
            r#"the source "home" in config.toml has no path"#,
        ),
        (
            "[[source]]\nname = 'home'\npath = ''",
            r#"the source "home" in config.toml has no path"#,
        ),
        (
            "[[source]]\nname = 'home'\npath = '~/a'\nmode = 'Poll'",
            r#"the mode of the source "home" in config.toml must be auto, watch or poll"#,
        ),
    ] {
        assert_eq!(refusal(text), message);
    }
}

#[test]
fn two_sources_with_the_same_name_or_folder_are_refused() {
    let real = tempfile::tempdir().unwrap();
    let folder = real.path().join("Claude");
    fs::create_dir(&folder).unwrap();
    let folder = folder.to_str().unwrap();
    let sources = |one: &str, other: &str| source("one", one) + &source("other", other);

    assert_eq!(
        refusal(&(source("home", "~/a") + &source("home", "~/b"))),
        r#"config.toml has two sources with the name "home""#
    );
    let mut same = vec![
        ("~/a".to_owned(), at_home("a")),
        ("~/a".to_owned(), "~/a/.".to_owned()),
        (folder.to_owned(), format!("{folder}/../Claude")),
    ];
    if cfg!(windows) {
        same.push(("~/a".to_owned(), at_home("A").replace('\\', "/")));
        same.push((
            r"\\wsl$\Ubuntu\home\me".to_owned(),
            r"\\wsl.localhost\ubuntu\home\me\".to_owned(),
        ));
    }
    for (one, other) in same {
        assert_eq!(
            refusal(&sources(&one, &other)),
            r#"the sources "one" and "other" in config.toml are the same folder"#,
            "{one} {other}"
        );
    }

    assert!(parse(&sources("~/a", "~/b")).is_ok());
    assert!(parse(&sources(folder, real.path().to_str().unwrap())).is_ok());
}

#[test]
fn a_link_to_another_source_is_the_same_folder() {
    let real = tempfile::tempdir().unwrap();
    let link = real.path().join("link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(real.path(), &link).unwrap();
    #[cfg(windows)]
    {
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "mklink", "/J"]).arg(&link).arg(real.path());
        assert!(command.output().unwrap().status.success());
    }
    let text = source("one", real.path().to_str().unwrap()) + &source("other", link.to_str().unwrap());
    assert!(matches!(parse(&text), Err(ConfigError::SameFolder(..))));
}

#[test]
fn a_price_needs_a_model_and_its_input_and_output_rates() {
    for (text, message) in [
        (
            "[prices.models.'']\ninput = 1\noutput = 2",
            "a price in config.toml has no model name",
        ),
        (
            "[prices.models.pear]\noutput = 2",
            "the price of pear in config.toml needs a rate for input",
        ),
        (
            "[prices.models.pear]\ninput = 2",
            "the price of pear in config.toml needs a rate for output",
        ),
        (
            "[prices.models.pear]\ninput = 1\noutput = 2\nfrom = 2026-12-01T10:00:00Z",
            "the price of pear in config.toml must start on a plain date, such as 2026-12-01",
        ),
    ] {
        assert_eq!(refusal(text), message);
    }
    for rate in ["-1", "nan", "inf", "1e-10", "1e300"] {
        assert_eq!(
            refusal(&format!(
                "[prices.models.pear]\ninput = 1\noutput = 2\ncache_read = {rate}"
            )),
            "the price of pear in config.toml has a rate for cache_read that isn't zero or more, to the nano-dollar"
        );
    }
}

#[test]
fn a_model_can_have_prices_with_different_starts_but_not_with_the_same() {
    let prices = |starts: [&str; 2]| {
        starts
            .map(|from| format!("[[prices.models.pear]]\ninput = 1\noutput = 2\n{from}\n"))
            .concat()
    };

    let config = parse(&prices(["", "from = 2026-12-01"])).unwrap();
    let starts: Vec<_> = config.price_overrides.iter().map(|price| price.starts_at).collect();
    assert_eq!(starts, [0, DECEMBER]);
    assert_eq!(config.warnings.len(), 2);

    for same in ["", "from = 2026-12-01"] {
        assert_eq!(
            refusal(&prices([same, same])),
            "config.toml has two prices for pear with the same start"
        );
    }
}

/// Starts at that time, and has a multiplier for each speed and region.
fn bundled(starts_at: i64, long_context: Option<u64>, speeds: &[&str], regions: &[&str]) -> Price {
    let rates = TokenRates {
        input: 1,
        output: 5,
        cache_read: None,
        cache_write_5m: None,
        cache_write_1h: None,
    };
    let multipliers = |names: &[&str]| -> BTreeMap<_, _> { names.iter().map(|name| (name.to_string(), 2)).collect() };
    Price {
        model: "pear".to_owned(),
        starts_at,
        rates,
        long_context: long_context.map(|threshold_tokens| LongContext {
            threshold_tokens,
            rates,
        }),
        web_search_nanodollars: None,
        speed_multipliers: multipliers(speeds),
        inference_region_multipliers: multipliers(regions),
    }
}

#[test]
fn what_an_override_hides_in_its_time_is_named() {
    const LONG: &str = "calls with over 200000 tokens of input cost its normal rates";
    const FAST: &str = "calls at fast speed are left unpriced";
    const US: &str = "calls in the us region are left unpriced";
    let day = 24 * 60 * 60 * 1000;
    let prices = [
        bundled(DECEMBER + 10 * day, None, &[], &["us"]),
        bundled(DECEMBER, Some(200_000), &["fast"], &[]),
        bundled(DECEMBER + 20 * day, None, &[], &[]),
    ];
    let effects = |model: &str, starts: &[&str]| -> Vec<String> {
        let entry = |start: &&str| format!("[[prices.models.{model}]]\ninput = 1\noutput = 2\n{start}\n");
        let text: String = starts.iter().map(entry).collect();
        let config = Config::parse(&text, &surroundings(), &prices).unwrap();
        let hidden = config
            .warnings
            .iter()
            .filter(|warning| matches!(warning, Warning::HiddenPrices { .. }));
        hidden.map(ToString::to_string).collect()
    };
    let warning = |from: &str, effects: &[&str]| {
        let effects = effects.join(", and ");
        format!(
            "the price of pear in config.toml{from} replaces everything that Lustrum knows about its price, so {effects}"
        )
    };

    assert_eq!(effects("pear", &[""]), [warning("", &[LONG, FAST, US])]);
    assert_eq!(
        effects("pear", &["from = 2026-12-11"]),
        [warning(" from 2026-12-11", &[US])]
    );
    assert_eq!(effects("pear", &["from = 2026-12-21"]), [""; 0]);
    assert_eq!(
        effects("pear", &["from = 2026-12-01", "from = 2026-12-11"]),
        [
            warning(" from 2026-12-01", &[LONG, FAST]),
            warning(" from 2026-12-11", &[US])
        ]
    );
    assert_eq!(
        effects("pear", &["", "from = 2026-11-01", "from = 2026-12-15"]),
        [
            warning("", &[LONG, FAST]),
            warning(" from 2026-11-01", &[LONG, FAST, US]),
            warning(" from 2026-12-15", &[US])
        ]
    );
    assert_eq!(effects("plum", &[""]), [""; 0]);
}

#[test]
fn an_unknown_key_beside_no_source_is_refused() {
    for (text, place, keys) in [
        (
            "[[sources]]\nname = 'home'\npath = '~/a'",
            "line 1, column 3",
            "sources",
        ),
        (
            "colour = 1\n[Source]\n[prices.models]",
            "line 2, column 2",
            "Source, colour",
        ),
    ] {
        let logged = format!(
            "config.toml has no source, but a key that isn't known at {place}. A source starts with [[source]]"
        );
        assert_eq!(refusal(text), logged);
        assert_eq!(
            parse(text).unwrap_err().in_full(),
            format!("{logged}. This isn't known: {keys}")
        );
    }

    for text in [
        "source = []\n[[sources]]\nname = 'home'",
        "[prices]\nauto_updates = false",
    ] {
        assert_eq!(parse(text).unwrap().warnings.len(), 1, "{text}");
    }
}

#[test]
fn every_refusal_has_a_kind_and_a_place_if_it_is_known() {
    use ConfigurationProblemKind::*;

    let place = |line, column| Some(Place { line, column });
    for (text, kind, expected) in [
        ("[[source]\n", Syntax, place(1, 10)),
        ("\nsource = 1", WrongType, place(2, 10)),
        ("sources = 1", UnknownKey, place(1, 1)),
        ("[[source]]", InvalidSource, None),
        ("[prices.models.pear]\ninput = 1", InvalidPrice, None),
    ] {
        let error = parse(text).unwrap_err();
        assert_eq!((error.kind(), error.place()), (kind, expected), "{text}");
    }
}

/// Every key that the types of the file can take, and those of them that are maps, where `*` stands for any name.
#[derive(Default)]
struct Keys {
    all: BTreeSet<String>,
    maps: BTreeSet<String>,
}

impl Keys {
    fn known() -> Self {
        let schema = schemars::schema_for!(file::File);
        let mut keys = Self::default();
        keys.take(schema.as_value(), schema.as_value(), "");
        keys
    }

    fn take(&mut self, root: &Value, node: &Value, path: &str) {
        let inside = |name: &str| format!("{path}.{name}").trim_start_matches('.').to_owned();
        let referred = node.get("$ref").and_then(Value::as_str);
        if let Some(referred) = referred.and_then(|to| root.pointer(to.trim_start_matches('#'))) {
            self.take(root, referred, path);
        }
        for choice in ["anyOf", "oneOf", "allOf"] {
            for node in node.get(choice).and_then(Value::as_array).into_iter().flatten() {
                self.take(root, node, path);
            }
        }
        for (name, node) in node.get("properties").and_then(Value::as_object).into_iter().flatten() {
            self.all.insert(inside(name));
            self.take(root, node, &inside(name));
        }
        if let Some(node) = node.get("additionalProperties").filter(|node| node.is_object()) {
            self.maps.insert(path.to_owned());
            self.take(root, node, &inside("*"));
        }
        if let Some(node) = node.get("items") {
            self.take(root, node, path);
        }
    }

    /// The keys that the TOML examples of a guide set.
    fn shown_in(&self, guide: &str) -> BTreeSet<String> {
        let mut shown = BTreeSet::new();
        for example in toml_examples(guide) {
            self.collect(&toml::Value::Table(example.parse().unwrap()), "", &mut shown);
        }
        shown
    }

    fn collect(&self, value: &toml::Value, path: &str, shown: &mut BTreeSet<String>) {
        match value {
            toml::Value::Table(table) => {
                for (name, value) in table {
                    let name = if self.maps.contains(path) { "*" } else { name };
                    let inside = format!("{path}.{name}").trim_start_matches('.').to_owned();
                    if name != "*" {
                        shown.insert(inside.clone());
                    }
                    self.collect(value, &inside, shown);
                }
            }
            toml::Value::Array(values) => {
                for value in values {
                    self.collect(value, path, shown);
                }
            }
            _ => {}
        }
    }
}

fn toml_examples(guide: &str) -> impl Iterator<Item = &str> {
    let blocks = guide.split("```toml\n").skip(1);
    blocks.filter_map(|block| block.split_once("```").map(|(example, _)| example))
}

#[test]
fn the_guide_shows_every_key_and_no_other() {
    let keys = Keys::known();

    let shown = keys.shown_in(GUIDE);

    let lacking: Vec<_> = keys.all.difference(&shown).collect();
    let unknown: Vec<_> = shown.difference(&keys.all).collect();
    assert!(lacking.is_empty(), "the guide lacks {lacking:#?}");
    assert!(unknown.is_empty(), "config.toml doesn't have {unknown:#?}");
    for example in toml_examples(GUIDE) {
        assert!(file::read(example).unwrap().1.is_empty(), "{example}");
    }
}

#[test]
fn a_key_is_missed_and_an_unknown_one_is_seen_at_any_depth() {
    let keys = Keys::known();
    for key in ["source.mode", "prices.auto_update", "prices.models.*.cache_write_1h"] {
        assert!(keys.all.contains(key), "{key} of {:?}", keys.all);
    }

    let shown = keys.shown_in("```toml\n[[source]]\nshed = 1\n[prices.models.\"a.b\"]\ninput = 1.0\n```\n");

    let expected = [
        "prices",
        "prices.models",
        "prices.models.*.input",
        "source",
        "source.shed",
    ];
    assert_eq!(shown.iter().collect::<Vec<_>>(), expected);
}

#[test]
fn the_guide_names_every_mode_of_a_source_and_no_other() {
    let line = toml_examples(GUIDE)
        .flat_map(str::lines)
        .find(|line| line.starts_with("mode = "));
    let (_, comment) = line.unwrap().split_once('#').unwrap();
    let comment = comment.replace("(default)", "").replace(" or ", " ");
    let named: Vec<_> = comment.split([' ', ',']).filter(|word| !word.is_empty()).collect();

    let modes: Vec<&str> = SourceMode::VARIANTS.iter().map(|&mode| mode.into()).collect();

    assert_eq!(named, modes);
    for mode in named {
        let config = parse(&format!("{}mode = '{mode}'\n", source("shed", &at_home("shed"))));
        assert_eq!(<&str>::from(config.unwrap().sources[0].mode), mode);
    }
}
