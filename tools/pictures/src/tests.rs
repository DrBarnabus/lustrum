use std::collections::BTreeSet;

use super::*;

const DOCUMENTS: [&str; 2] = ["README.md", "docs/app.md"];

#[test]
fn the_documents_show_the_pictures_that_are_made_and_no_others() {
    let checkout = Path::new(CHECKOUT);
    let made: BTreeSet<_> = PAGES
        .iter()
        .flat_map(|page| APPEARANCES.map(|appearance| file_name(page, appearance)))
        .collect();
    let kept: BTreeSet<_> = fs::read_dir(checkout.join(FOLDER))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let shown: BTreeSet<_> = DOCUMENTS
        .map(|document| fs::read_to_string(checkout.join(document)).unwrap())
        .iter()
        .flat_map(|text| text.split(['"', '(', ')']))
        .filter(|part| part.ends_with(".png"))
        .filter_map(|path| path.rsplit('/').next())
        .map(str::to_owned)
        .collect();
    assert_eq!(kept, made, "in {FOLDER}. Run 'just pictures'.");
    assert_eq!(shown, made, "in {DOCUMENTS:?}");
}
