//! Integration tests for the Winterfest Wonders (pack 11 / 1064-card) overlay bundle.
//! Runs in its own test binary so the process-global bundle loads `data/bundle_winter.json`
//! without affecting the rest of the test suite.
#![cfg(feature = "environment")]

use swb_core::bundle::{load_bundle, Bundle};
use swb_core::engine::{Engine, GameConfig};
use swb_core::obs::{encode_v3, OBS_V3_SIZE};
use swb_core::obs_v4::{encode_v4_from_engine, obs_v4_vocab_json, ObsV4Unknown, OBS_V4_SIZE};
use swb_core::state::{BoardCard, CardOrigin, Command, DeckEntry, HandCard};

fn winter() -> &'static Bundle {
    load_bundle(concat!(env!("CARGO_MANIFEST_DIR"), "/data/bundle_winter.json")).expect("load data/bundle_winter.json")
}

fn blank_engine(class_a: i64, class_b: i64, deck_a_id: i64, deck_b_id: i64) -> Engine {
    let b = winter();
    let ca = b.card(deck_a_id).unwrap();
    let cb = b.card(deck_b_id).unwrap();
    let cfg = GameConfig { starting_player: Some(0), enable_mulligan: false, ..GameConfig::official() };
    let mut e = Engine::new(vec![ca; 40], vec![cb; 40], class_a, class_b, 77, cfg);
    e.reset(Some(77)).unwrap();
    e.pm(0).hand.clear();
    e.pm(1).hand.clear();
    e.pm(0).max_mana = 10;
    e.pm(0).mana = 10;
    e.pm(0).turns_started = 8;
    e.pm(1).max_mana = 10;
    e.pm(1).mana = 10;
    e.pm(1).turns_started = 8;
    e
}

fn give_hand(e: &mut Engine, seat: i64, card_id: i64) -> i64 {
    let def = winter().card(card_id).unwrap();
    let eid = e.state.allocate_entity_id();
    e.pm(seat).hand.push(HandCard::new(def, eid));
    eid
}

fn play_card(e: &mut Engine, card_id: i64, mode_id: &'static str) {
    let eid = give_hand(e, 0, card_id);
    let idx = e.p(0).hand.iter().position(|c| c.entity_id == eid).unwrap() as i64;
    e.apply(&Command::PlayCard { player_index: 0, hand_index: idx, mode_id: mode_id.into() }).unwrap();
}

#[test]
fn winter_bundle_inventory_and_v4_vocab() {
    let b = winter();
    assert_eq!(b.cards.len(), 1064);
    assert_eq!(b.cards.iter().filter(|c| c.is_collectible).count(), 965);
    assert_eq!(b.rules_sha256, "cccb086b1919c3439770f3b6303b650c618e8fb2b6c63fb7d49146fb95c31e47");
    // Balance adjustment: Holy Knight (10361120) listener is now owner_turn + once_per_turn.
    let hk = b.listeners_for(10361120);
    assert_eq!(hk.len(), 1);
    assert_eq!(hk[0].turn_scope, swb_core::types::TurnScope::OwnerTurn);
    assert!(hk[0].once_per_turn);
    // V4 vocab accepts all 1064 cards cleanly.
    let vocab: serde_json::Value = serde_json::from_str(&obs_v4_vocab_json().unwrap()).unwrap();
    assert_eq!(vocab["count"].as_u64().unwrap(), 1064);
    assert_eq!(vocab["entries"].as_array().unwrap().len(), 1064);
}

#[test]
fn add_tribe_snowman_on_onion_triggers_snowman_listener_on_entry() {
    let mut e = blank_engine(3, 2, 10001110, 10001110);
    let watcher = winter().card(11122120).unwrap();
    e.summon_follower_to_board(0, watcher, "effect_summon", CardOrigin::Token);
    e.settle().unwrap();
    let hand_before = e.p(0).hand.len();
    play_card(&mut e, 11134110, "normal");
    let onions: Vec<_> =
        e.p(0).board.iter().filter_map(BoardCard::as_unit).filter(|u| u.definition.card_id == 90032110).collect();
    assert_eq!(onions.len(), 3);
    assert!(onions.iter().all(|u| u.has_tribe_id(22) && u.has_tribe_name("雪人")));
    assert_eq!(e.p(0).hand.len(), hand_before + 3);
}

#[test]
fn grant_ignores_ward_and_ignores_ward_passive_bypass_enemy_ward() {
    let mut e = blank_engine(3, 2, 10001110, 10001110);
    let ward = winter().card(90001130).unwrap();
    e.summon_follower_to_board(1, ward, "effect_summon", CardOrigin::Token);
    let storm = winter().card(90001140).unwrap();
    let sid = e.summon_follower_to_board(0, storm, "effect_summon", CardOrigin::Token).unwrap();
    e.settle().unwrap();
    assert!(!e
        .legal_commands()
        .unwrap()
        .iter()
        .any(|c| matches!(c, Command::Attack { attacker_id, target_id: None, .. } if *attacker_id == sid)));
    play_card(&mut e, 11132310, "normal");
    if e.state.pending_choice().is_some() {
        let opt = e.state.pending_choice().unwrap().options[0].option_id.clone();
        e.apply(&Command::Choose { player_index: 0, option_id: opt }).unwrap();
    }
    assert!(e.unit_ignores_ward(e.find_unit(sid).unwrap()));
    assert!(e
        .legal_commands()
        .unwrap()
        .iter()
        .any(|c| matches!(c, Command::Attack { attacker_id, target_id: None, .. } if *attacker_id == sid)));
}

#[test]
fn grant_attack_ability_enhance9_deals_source_attack_aoe() {
    let mut e = blank_engine(2, 2, 10001110, 10001110);
    let dummy = winter().card(10001110).unwrap();
    e.summon_follower_to_board(1, dummy, "effect_summon", CardOrigin::Token);
    e.summon_follower_to_board(1, dummy, "effect_summon", CardOrigin::Token);
    e.settle().unwrap();
    play_card(&mut e, 11124110, "enhance_9");
    let u = e.p(0).board.iter().filter_map(BoardCard::as_unit).find(|u| u.definition.card_id == 11124110).unwrap();
    let aid = u.entity_id;
    assert_eq!(u.granted_attack_abilities.len(), 1);
    assert!(e.unit_ignores_ward(u));
    e.apply(&Command::Attack { player_index: 0, attacker_id: aid, target_id: None }).unwrap();
    assert!(e.p(1).board.is_empty());
}

#[test]
fn cannot_attack_unless_overflow_blocks_below_7_and_unlocks_at_7() {
    let mut e = blank_engine(4, 2, 10001110, 10001110);
    e.pm(0).max_mana = 6;
    e.pm(0).mana = 6;
    play_card(&mut e, 11141310, "normal");
    let did =
        e.p(0).board.iter().filter_map(BoardCard::as_unit).find(|u| u.definition.card_id == 90041120).unwrap().entity_id;
    let u = e.find_unit_mut(did).unwrap();
    u.summoned_this_turn = false;
    u.can_attack = true;
    u.rush_only = false;
    assert!(!e
        .legal_commands()
        .unwrap()
        .iter()
        .any(|c| matches!(c, Command::Attack { attacker_id, .. } if *attacker_id == did)));
    let mut v3 = vec![0u8; OBS_V3_SIZE];
    encode_v3(&e, 0, &mut v3).unwrap();
    assert_eq!(v3[104 + 7] & 128, 0, "can_attack_leader bit must be 0 before overflow");
    e.pm(0).max_mana = 7;
    assert!(e
        .legal_commands()
        .unwrap()
        .iter()
        .any(|c| matches!(c, Command::Attack { attacker_id, target_id: None, .. } if *attacker_id == did)));
    encode_v3(&e, 0, &mut v3).unwrap();
    assert_ne!(v3[104 + 7] & 128, 0, "can_attack_leader bit must be 1 in overflow");
    let mut v4 = vec![0u8; OBS_V4_SIZE];
    encode_v4_from_engine(&e, 0, 0, &ObsV4Unknown::default(), &mut v4).unwrap();
}

#[test]
fn summon_mode_id_crystallize2_summons_activatable_amulets() {
    let mut e = blank_engine(4, 2, 10001110, 10001110);
    play_card(&mut e, 11144120, "normal");
    let crystals: Vec<_> = e
        .p(0)
        .board
        .iter()
        .filter_map(BoardCard::as_amulet)
        .filter(|a| a.definition.card_id == 11144120 && a.play_mode_id.as_deref() == Some("crystallize_2"))
        .collect();
    assert_eq!(crystals.len(), 2);
}

#[test]
fn leader_damaged_this_turn_and_leader_damaged_crest() {
    let mut e = blank_engine(5, 2, 10001110, 10001110);
    assert!(!e.p(0).leader_damaged_this_turn);
    play_card(&mut e, 11154110, "normal");
    assert!(e.p(0).leader_damaged_this_turn);
    assert!(e.p(1).leader_damaged_this_turn);
    let bat = e.p(0).board.iter().filter_map(BoardCard::as_unit).find(|u| u.definition.card_id == 90051120);
    assert!(bat.is_some(), "leader_damaged crest should summon a Bat");
    assert!(bat.unwrap().has_rt(swb_core::kw::Rt::Rush));
    play_card(&mut e, 11153310, "normal");
    assert!(e.p(0).board.iter().filter_map(BoardCard::as_unit).any(|u| u.definition.card_id == 90001140));
    e.apply(&Command::EndTurn { player_index: 0 }).unwrap();
    assert!(!e.p(0).leader_damaged_this_turn);
    assert!(!e.p(1).leader_damaged_this_turn);
}

#[test]
fn highest_cost_tutor_and_controller_deck_count_and_health_compare() {
    let mut e = blank_engine(7, 2, 10001110, 10001110);
    let c2 = winter().card(10001110).unwrap();
    let c9 = winter().card(11124110).unwrap();
    e.pm(0).deck = vec![DeckEntry::plain(c2), DeckEntry::plain(c9), DeckEntry::plain(c2)].into();
    play_card(&mut e, 11173110, "enhance_10");
    let drawn = e.p(0).hand.last().unwrap();
    assert_eq!(drawn.card_id(), 11124110);
    assert_eq!(drawn.current_cost(), 0);

    e.pm(0).mana = 10;
    e.pm(0).health = 18;
    e.pm(1).health = 15;
    play_card(&mut e, 11173310, "normal");
    assert_eq!(e.p(1).health, 13);
    e.pm(0).health = 10;
    e.pm(1).health = 15;
    play_card(&mut e, 11173310, "normal");
    assert_eq!(e.p(0).health, 13);

    let mut e2 = blank_engine(0, 2, 10001110, 10001110);
    play_card(&mut e2, 11104110, "normal");
    let eid =
        e2.p(0).board.iter().filter_map(BoardCard::as_unit).find(|u| u.definition.card_id == 11104110).unwrap().entity_id;
    e2.apply(&Command::Evolve { player_index: 0, unit_id: eid }).unwrap();
    assert!(e2.p(0).emblems.iter().any(|em| &*em.emblem_id == "winterfest_11104112"));
}

#[test]
fn source_emblem_countdown_crest_deals_countdown_damage() {
    let mut e = blank_engine(2, 2, 10001110, 10001110);
    let target = winter().card(11124110).unwrap();
    let tid = e.summon_follower_to_board(1, target, "effect_summon", CardOrigin::Token).unwrap();
    e.settle().unwrap();
    e.find_unit_mut(tid).unwrap().max_health = 10;
    e.find_unit_mut(tid).unwrap().health = 10;
    let hp_before = e.find_unit(tid).unwrap().health;
    play_card(&mut e, 11124120, "enhance_4");
    play_card(&mut e, 11122110, "enhance_3");
    let cd = e.p(0).emblems.iter().find(|em| &*em.emblem_id == "winterfest_11124122").unwrap().countdown;
    assert_eq!(cd, Some(4));
    e.apply(&Command::EndTurn { player_index: 0 }).unwrap();
    assert_eq!(e.find_unit(tid).unwrap().health, hp_before - 4);
}

#[test]
fn add_card_to_enemy_hand_respects_enemy_leader_target() {
    let mut e = blank_engine(2, 2, 10001110, 10001110);
    let opp_before = e.p(1).hand.len();
    let own_before = e.p(0).hand.len();
    play_card(&mut e, 11121110, "normal");
    assert_eq!(e.p(0).hand.len(), own_before + 2);
    assert_eq!(e.p(1).hand.len(), opp_before + 1);
    assert_eq!(e.p(1).hand.last().unwrap().card_id(), 90021350);
}

#[test]
fn water_mirror_buffs_summons_before_krulle_crest() {
    let b = winter();
    for crest in [false, true] {
        let mut e = blank_engine(1, 2, 10001130, 10001130);
        let existing =
            e.summon_follower_to_board(0, b.card(10001130).unwrap(), "effect_summon", CardOrigin::Token).unwrap();
        e.settle().unwrap();
        let before = e.find_unit(existing).unwrap();
        let expected_existing = (before.attack + 1, before.health + 1);
        if crest {
            e.add_emblem_to_player(0, b.emblem_def("krulle_heir_to_unkilling").unwrap(), b.card(10314110).unwrap())
                .unwrap();
        }
        let ids = [10011110, 10111110, 10001130, 10001130];
        e.pm(0).deck = ids.iter().map(|&id| DeckEntry::plain(b.card(id).unwrap())).collect::<Vec<_>>().into();
        play_card(&mut e, 10813310, "normal");
        let existing = e.find_unit(existing).unwrap();
        assert_eq!((existing.attack, existing.health), expected_existing);
        let mut summoned: Vec<_> = e
            .p(0)
            .board
            .iter()
            .filter_map(BoardCard::as_unit)
            .filter(|u| u.definition.card_id != 10001130)
            .map(|u| (u.definition.card_id, u.attack, u.health))
            .collect();
        summoned.sort_unstable();
        let bonus = if crest { 0 } else { 1 };
        assert_eq!(summoned, vec![(10011110, 1 + bonus, 1 + bonus), (10111110, 2 + bonus, 1 + bonus)]);
        assert!(e.state.destroyed_followers.is_empty());
    }
}
