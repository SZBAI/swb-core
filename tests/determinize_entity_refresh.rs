use serde_json::Value;
use swb_core::env::{self, Env};
use swb_core::search::determinize::{determinize, Belief};
use swb_core::search::rng::Rng;

fn fixture(index: usize) -> (i64, Vec<swb_core::bundle::Card>) {
    swb_core::bundle::load_bundle(concat!(env!("CARGO_MANIFEST_DIR"), "/data/bundle.json")).unwrap();
    let v: Value = serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/data/decks/fixtures.json")).unwrap()).unwrap();
    let d = &v[index];
    let cards: Vec<i64> = d["card_ids"].as_array().unwrap().iter().map(|x| x.as_i64().unwrap()).collect();
    (d["class_id"].as_i64().unwrap(), env::deck_from_ids(&cards).unwrap())
}

#[test]
fn determinize_forces_refresh_of_rulebook_derived_hand_fields() {
    let (ca, da) = fixture(0);
    let (cb, db) = fixture(1);
    let mut e = Env::new(da, ca, db, cb, 1);
    e.reset(1).unwrap();
    e.action_mask().unwrap();
    assert_eq!(e.core.entity_check_version, e.core.state_version);

    let w = determinize(&e, 0, &Belief::Oracle, &mut Rng::new(1));
    assert_eq!(w.core.entity_check_version, -1);
}
