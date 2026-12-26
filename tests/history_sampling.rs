#![cfg(feature = "search")]

use serde_json::json;
use swb_core::bundle::load_bundle;
use swb_core::search::live::build;

#[test]
fn distinct_history_draws_are_weighted_by_physical_records() {
    load_bundle(concat!(env!("CARGO_MANIFEST_DIR"), "/data/bundle.json")).unwrap();
    // Cygames FAQ: first draw is uniform among destroyed records, then
    // exclude the selected name (not just the selected record).
    for (card, class, ids) in [(10572310, 7, [10001110, 10011110, 10111110]), (10664110, 6, [10062210, 10161210, 10163210])]
    {
        let spell = card == 10572310;
        let history: Vec<_> = [12, 3, 1]
            .into_iter()
            .zip(ids)
            .flat_map(|(count, id)| (0..count).map(move |_| json!({"card": id, "turn": 9, "cause": "effect_destroy"})))
            .collect();
        let mut first_a = 0;
        let mut second_b_given_a = 0;
        for seed in 0..300 {
            let spec = serde_json::from_value(json!({
                "seed": seed, "first": 0, "turn": 13,
                "me": {"class_id": class, "pp": 10, "max_pp": 10, "turns_started": 7,
                       "hand": if spell { vec![card, 10001130] } else { vec![card] },
                       "deck": [10001130, 10001130], "destroyed": history},
                "opp": {"class_id": 2, "turns_started": 6, "deck_count": 20}
            }))
            .unwrap();
            let mut env = build(&spec).unwrap();
            env.step(1).unwrap();
            let selected: Vec<i64> = if spell {
                env.step(45).unwrap();
                env.core.p(0).hand.iter().map(|h| h.card_id()).collect()
            } else {
                env.core.p(0).board.iter().skip(1).map(|b| b.definition().card_id).collect()
            };
            assert_eq!(selected.len(), 2);
            assert_ne!(selected[0], selected[1]);
            assert!(selected.iter().all(|id| ids.contains(id)));
            if selected[0] == ids[0] {
                first_a += 1;
                second_b_given_a += usize::from(selected[1] == ids[1]);
            }
        }
        // A: 12/16, B given A: 3/4. Fixed seeds avoid flaky assertions;
        // broad bounds reject uniform-by-name while tolerating sampling variance.
        assert!((195..=255).contains(&first_a), "{card}: {first_a}");
        assert!(
            second_b_given_a * 100 >= first_a * 65 && second_b_given_a * 100 <= first_a * 85,
            "{card}: {second_b_given_a}/{first_a}"
        );
    }
}
