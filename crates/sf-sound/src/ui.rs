// SPDX-License-Identifier: GPL-3.0-or-later
//! The UI samples of `SndTracks.lua` (`SndAddUiSample`), by the event the engine plays them
//! for. The file names are the script's own, so a front cannot invent a UI sound; the corpus
//! test checks every mapping back against the shipped text (`docs/spec/SOUND-01.md`
//! SOUND-01-5).

/// A UI sample the scripts name, by what it announces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum UiCue {
    /// `kMnuSoundClick`: `ui_default_click.wav`.
    Click,
    /// `kMnuSoundError`: `ui_default_error.wav`.
    Error,
    /// `kUiSoundAltX`: `dummy_silence.wav`.
    AltX,
    /// `kUiSoundCheerio`: `ui_cheerio.wav`.
    Cheerio,
    /// `kUiSoundAlarm`: `ui_alarm.wav`.
    Alarm,
    /// `kUiSoundMenuOpen`: `ui_default_open.wav`.
    MenuOpen,
    /// `kUiSoundMenuClose`: `ui_default_close.wav`.
    MenuClose,
    /// `kUiSoundGotoSuccess`: `ui_default_click.wav`.
    GotoSuccess,
    /// `kUiSoundGotoFailed`: `ui_default_error.wav`.
    GotoFailed,
    /// `kUiSoundItemTake`: `ui_default_take.wav`.
    ItemTake,
    /// `kUiSoundItemDestroy`: `ui_default_destroy_item.wav`.
    ItemDestroy,
    /// `kUiSoundEquipmentDrop`: `ui_default_drop.wav`.
    EquipmentDrop,
    /// `kUiSoundScrollTake`: `ui_plans_scroll_take.wav`.
    ScrollTake,
    /// `kUiSoundSpellTake`: `ui_default_klick.wav`.
    SpellTake,
    /// `kUiSoundSpellToBook`: `ui_spellbook_write_spell.wav`.
    SpellToBook,
    /// `kUiSoundSpellMem`: `ui_spellbook_learn_spell.wav`.
    SpellMem,
    /// `kUiSoundSpellForget`: `ui_spellbook_spell_forget.wav`.
    SpellForget,
    /// `kUiSoundPagingSpellbook`: `ui_default_paging.wav`.
    PagingSpellbook,
    /// `kUiSoundRecruitUnit`: `ui_default_click.wav`.
    RecruitUnit,
    /// `kUiSoundPlaceBuilding`: `dummy_silence.wav`.
    PlaceBuilding,
    /// `kUiSoundPortal`: `world_enter_portal.wav`.
    Portal,
    /// `kUiSoundPlanScrollTake`: `ui_plans_scroll_take.wav`.
    PlanScrollTake,
    /// `kUiSoundPlanScrollDrop`: `ui_default_drop.wav`.
    PlanScrollDrop,
    /// `kUiSoundPlanScrollPlace`: `ui_plans_scroll_drop.wav`.
    PlanScrollPlace,
    /// `kUiSoundPlanBuildingDrop`: `ui_plans_scroll_drop.wav`.
    PlanBuildingDrop,
    /// `kUiSoundQuestboxItemDrop`: `ui_default_drop.wav`.
    QuestboxItemDrop,
    /// `kUiSoundRuneTake`: `ui_runeboard_rune_take.wav`.
    RuneTake,
    /// `kUiSoundRuneDrop`: `ui_runeboard_rune_drop.wav`.
    RuneDrop,
    /// `kUiSoundMonumentActivate`: `ui_runeboard_rune_activate.wav`.
    MonumentActivate,
    /// `kUiSoundMerchantHilight`: `ui_default_click.wav`.
    MerchantHilight,
    /// `kUiSoundBuildingDone`: `ui_building_ready.wav`.
    BuildingDone,
    /// `kUiSoundBuildingHit`: `dummy_silence.wav`.
    BuildingHit,
    /// `kUiSoundMenuLootOpen`: `ui_other_lootmenu.wav`.
    MenuLootOpen,
    /// `kUiSoundSummonHero`: `ui_default_click.wav`.
    SummonHero,
    /// `kUiSoundSummonWorker`: `ui_default_click.wav`.
    SummonWorker,
    /// `kUiSoundLevelUp`: `ui_level_up.wav`.
    LevelUp,
    /// `kUiSoundJingleAttack`: `ui_jingle_attack.wav`.
    JingleAttack,
    /// `kUiSoundJingleAttackAlliance`: `ui_jingle_attack.wav`.
    JingleAttackAlliance,
    /// `kUiSoundAttackedUnit`: `dummy_silence.wav`.
    AttackedUnit,
    /// `kUiSoundAttackedHero`: `dummy_silence.wav`.
    AttackedHero,
    /// `kUiSoundEnemySpotted`: `ui_lookout.wav`.
    EnemySpotted,
    /// `kUiSoundKilledHero`: `dummy_silence.wav`.
    KilledHero,
    /// `kUiSoundPlayerBind`: `object_bindstone_activate.wav`.
    PlayerBind,
    /// `kUiSoundInterjection`: `ui_interjection.wav`.
    Interjection,
    /// `kUiSoundSelectBuilding`: `ui_select_building.wav`.
    SelectBuilding,
    /// `kUiSoundArmourLeather`: `ui_equipment_armour_leather.wav`.
    ArmourLeather,
    /// `kUiSoundArmourChain`: `ui_equipment_armour_chain.wav`.
    ArmourChain,
    /// `kUiSoundArmourPlate`: `ui_equipment_armour_plate.wav`.
    ArmourPlate,
    /// `kUiSoundArmourCloth`: `ui_equipment_armour_cloth.wav`.
    ArmourCloth,
    /// `kUiSoundShieldWood`: `ui_equipment_shield_wood.wav`.
    ShieldWood,
    /// `kUiSoundShieldMetal`: `ui_equipment_shield_metal.wav`.
    ShieldMetal,
    /// `kUiSoundWeaponSword`: `ui_equipment_weapon_sword.wav`.
    WeaponSword,
    /// `kUiSoundWeaponMetal`: `ui_equipment_weapon_metal.wav`.
    WeaponMetal,
    /// `kUiSoundWeaponWood`: `ui_equipment_weapon_wood.wav`.
    WeaponWood,
    /// `kUiSoundWeaponAxe`: `ui_equipment_weapon_axe.wav`.
    WeaponAxe,
    /// `kUiSoundRing`: `ui_equipment_ring.wav`.
    Ring,
    /// `kUiSoundScroll`: `ui_equipment_scroll.wav`.
    Scroll,
    /// `kUiSoundBuildHouseSuccess`: `ui_plans_place_building.wav`.
    BuildHouseSuccess,
    /// `kUiSoundBuildHouseFailed`: `ui_default_error.wav`.
    BuildHouseFailed,
    /// `kUiSoundSetRallyPointSuccess`: `ui_place_flag.wav`.
    SetRallyPointSuccess,
    /// `kUiSoundSetRallyPointFailed`: `ui_default_error.wav`.
    SetRallyPointFailed,
    /// `kUiSoundCastSpellFailed`: `ui_default_error.wav`.
    CastSpellFailed,
    /// `kUiSoundStartWorkAtBuildingSuccess`: `ui_select_building.wav`.
    StartWorkAtBuildingSuccess,
    /// `kUiSoundStartWorkAtBuildingFailed`: `ui_default_error.wav`.
    StartWorkAtBuildingFailed,
    /// `kUiSoundAttackSuccess`: `ui_attack_success.wav`.
    AttackSuccess,
    /// `kUiSoundAttackFailed`: `ui_default_error.wav`.
    AttackFailed,
    /// `kUiSoundAttackBuildingSuccess`: `ui_attack_success.wav`.
    AttackBuildingSuccess,
    /// `kUiSoundAttackBuildingFailed`: `ui_default_error.wav`.
    AttackBuildingFailed,
    /// `kUiSoundCutTreeSuccess`: `ui_cut_tree_success.wav`.
    CutTreeSuccess,
    /// `kUiSoundCutTreeFailed`: `ui_default_error.wav`.
    CutTreeFailed,
    /// `kUiSoundCrushStoneSuccess`: `ui_crush_stone_success.wav`.
    CrushStoneSuccess,
    /// `kUiSoundCrushStoneFailed`: `ui_default_error.wav`.
    CrushStoneFailed,
    /// `kUiSoundCollectBrushWoodSuccess`: `ui_default_click.wav`.
    CollectBrushWoodSuccess,
    /// `kUiSoundCollectBrushWoodFailed`: `ui_default_error.wav`.
    CollectBrushWoodFailed,
    /// `kUiSoundCollectCoalSuccess`: `ui_collect_coal_success.wav`.
    CollectCoalSuccess,
    /// `kUiSoundCollectCoalFailed`: `ui_default_error.wav`.
    CollectCoalFailed,
    /// `kUiSoundCollectIronSuccess`: `ui_collect_iron_success.wav`.
    CollectIronSuccess,
    /// `kUiSoundCollectIronFailed`: `ui_default_error.wav`.
    CollectIronFailed,
    /// `kUiSoundFollowSuccess`: `ui_follow_success.wav`.
    FollowSuccess,
    /// `kUiSoundFollowFailed`: `ui_default_error.wav`.
    FollowFailed,
    /// `kUiSoundLootSuccess`: `ui_default_click.wav`.
    LootSuccess,
    /// `kUiSoundLootFailed`: `ui_default_error.wav`.
    LootFailed,
    /// `kUiSoundRollLoamSuccess`: `ui_default_click.wav`.
    RollLoamSuccess,
    /// `kUiSoundRollLoamFailed`: `ui_default_error.wav`.
    RollLoamFailed,
    /// `kUiSoundTradeSuccess`: `ui_trade_success.wav`.
    TradeSuccess,
    /// `kUiSoundTradeFailed`: `ui_default_error.wav`.
    TradeFailed,
    /// `kUiSoundTalkFailed`: `ui_default_error.wav`.
    TalkFailed,
    /// `kUiSoundTalkSuccess`: `ui_default_click.wav`.
    TalkSuccess,
    /// `kUiSoundobject_attack_signal_troops`: `object_attack_signal_troops.wav`.
    ObjectAttackSignalTroops,
    /// `kUiSoundobject_colosseum_applause`: `object_colosseum_applause.wav`.
    ObjectColosseumApplause,
    /// `kUiSoundobject_colosseum_boohs`: `object_colosseum_boohs.wav`.
    ObjectColosseumBoohs,
    /// `kUiSoundobject_colosseum_cheers`: `object_colosseum_cheers.wav`.
    ObjectColosseumCheers,
    /// `kUiSoundobject_dragon_spawn`: `object_dragon_spawn.wav`.
    ObjectDragonSpawn,
    /// `kUiSoundobject_empyria_bard_1`: `object_empyria_bard_1.wav`.
    ObjectEmpyriaBard1,
    /// `kUiSoundobject_empyria_bard_2`: `object_empyria_bard_2.wav`.
    ObjectEmpyriaBard2,
    /// `kUiSoundobject_empyria_bard_3`: `object_empyria_bard_3.wav`.
    ObjectEmpyriaBard3,
    /// `kUiSoundobject_empyria_bard_4`: `object_empyria_bard_4.wav`.
    ObjectEmpyriaBard4,
    /// `kUiSoundobject_empyria_bazaar_1`: `object_empyria_bazaar_1.wav`.
    ObjectEmpyriaBazaar1,
    /// `kUiSoundobject_empyria_bazaar_2`: `object_empyria_bazaar_2.wav`.
    ObjectEmpyriaBazaar2,
    /// `kUiSoundobject_empyria_crowd_1`: `object_empyria_crowd_1.wav`.
    ObjectEmpyriaCrowd1,
    /// `kUiSoundobject_empyria_crowd_2`: `object_empyria_crowd_2.wav`.
    ObjectEmpyriaCrowd2,
    /// `kUiSoundobject_howling_heads`: `object_howling_heads.wav`.
    ObjectHowlingHeads,
    /// `kUiSoundobject_pentacle_destroyed`: `object_pentacle_destroyed.wav`.
    ObjectPentacleDestroyed,
    /// `kUiSoundobject_sacred_freedom`: `object_sacred_freedom.wav`.
    ObjectSacredFreedom,
    /// `kUiSoundobject_stoneexplosion`: `object_stoneexplosion.wav`.
    ObjectStoneexplosion,
    /// `kUiSoundobject_volcano_grumble`: `object_volcano_grumble.wav`.
    ObjectVolcanoGrumble,
}

impl UiCue {
    /// Every cue, in declaration order.
    pub const ALL: [UiCue; 106] = [
        UiCue::Click,
        UiCue::Error,
        UiCue::AltX,
        UiCue::Cheerio,
        UiCue::Alarm,
        UiCue::MenuOpen,
        UiCue::MenuClose,
        UiCue::GotoSuccess,
        UiCue::GotoFailed,
        UiCue::ItemTake,
        UiCue::ItemDestroy,
        UiCue::EquipmentDrop,
        UiCue::ScrollTake,
        UiCue::SpellTake,
        UiCue::SpellToBook,
        UiCue::SpellMem,
        UiCue::SpellForget,
        UiCue::PagingSpellbook,
        UiCue::RecruitUnit,
        UiCue::PlaceBuilding,
        UiCue::Portal,
        UiCue::PlanScrollTake,
        UiCue::PlanScrollDrop,
        UiCue::PlanScrollPlace,
        UiCue::PlanBuildingDrop,
        UiCue::QuestboxItemDrop,
        UiCue::RuneTake,
        UiCue::RuneDrop,
        UiCue::MonumentActivate,
        UiCue::MerchantHilight,
        UiCue::BuildingDone,
        UiCue::BuildingHit,
        UiCue::MenuLootOpen,
        UiCue::SummonHero,
        UiCue::SummonWorker,
        UiCue::LevelUp,
        UiCue::JingleAttack,
        UiCue::JingleAttackAlliance,
        UiCue::AttackedUnit,
        UiCue::AttackedHero,
        UiCue::EnemySpotted,
        UiCue::KilledHero,
        UiCue::PlayerBind,
        UiCue::Interjection,
        UiCue::SelectBuilding,
        UiCue::ArmourLeather,
        UiCue::ArmourChain,
        UiCue::ArmourPlate,
        UiCue::ArmourCloth,
        UiCue::ShieldWood,
        UiCue::ShieldMetal,
        UiCue::WeaponSword,
        UiCue::WeaponMetal,
        UiCue::WeaponWood,
        UiCue::WeaponAxe,
        UiCue::Ring,
        UiCue::Scroll,
        UiCue::BuildHouseSuccess,
        UiCue::BuildHouseFailed,
        UiCue::SetRallyPointSuccess,
        UiCue::SetRallyPointFailed,
        UiCue::CastSpellFailed,
        UiCue::StartWorkAtBuildingSuccess,
        UiCue::StartWorkAtBuildingFailed,
        UiCue::AttackSuccess,
        UiCue::AttackFailed,
        UiCue::AttackBuildingSuccess,
        UiCue::AttackBuildingFailed,
        UiCue::CutTreeSuccess,
        UiCue::CutTreeFailed,
        UiCue::CrushStoneSuccess,
        UiCue::CrushStoneFailed,
        UiCue::CollectBrushWoodSuccess,
        UiCue::CollectBrushWoodFailed,
        UiCue::CollectCoalSuccess,
        UiCue::CollectCoalFailed,
        UiCue::CollectIronSuccess,
        UiCue::CollectIronFailed,
        UiCue::FollowSuccess,
        UiCue::FollowFailed,
        UiCue::LootSuccess,
        UiCue::LootFailed,
        UiCue::RollLoamSuccess,
        UiCue::RollLoamFailed,
        UiCue::TradeSuccess,
        UiCue::TradeFailed,
        UiCue::TalkFailed,
        UiCue::TalkSuccess,
        UiCue::ObjectAttackSignalTroops,
        UiCue::ObjectColosseumApplause,
        UiCue::ObjectColosseumBoohs,
        UiCue::ObjectColosseumCheers,
        UiCue::ObjectDragonSpawn,
        UiCue::ObjectEmpyriaBard1,
        UiCue::ObjectEmpyriaBard2,
        UiCue::ObjectEmpyriaBard3,
        UiCue::ObjectEmpyriaBard4,
        UiCue::ObjectEmpyriaBazaar1,
        UiCue::ObjectEmpyriaBazaar2,
        UiCue::ObjectEmpyriaCrowd1,
        UiCue::ObjectEmpyriaCrowd2,
        UiCue::ObjectHowlingHeads,
        UiCue::ObjectPentacleDestroyed,
        UiCue::ObjectSacredFreedom,
        UiCue::ObjectStoneexplosion,
        UiCue::ObjectVolcanoGrumble,
    ];

    /// The equipment samples whose trigger the original left unfinished (every `SndTracks.lua`
    /// row carries a `--todo sound` marker) and for which the engine gives **no** item -> material
    /// rule (`SOUND-01-14`; the only material column is the weapon's, `0x0068B986`). A consumer
    /// (the character window's equip action) has nothing to look up; it calls
    /// [`SoundSystem::play_ui`](crate::SoundSystem::play_ui) with one of these, and the *choice*
    /// is open (draft: the worn mesh's material word, RENDER-01-24).
    ///
    /// The engine's own equip cue is **not** one of these: an item move plays the move's sample by
    /// its destination page ([`UiCue::move_cue`], `SOUND-01-24`), which is
    /// [`UiCue::EquipmentDrop`] for every worn slot.
    pub const EQUIPMENT: [UiCue; 12] = [
        UiCue::ArmourLeather,
        UiCue::ArmourChain,
        UiCue::ArmourPlate,
        UiCue::ArmourCloth,
        UiCue::ShieldWood,
        UiCue::ShieldMetal,
        UiCue::WeaponSword,
        UiCue::WeaponMetal,
        UiCue::WeaponWood,
        UiCue::WeaponAxe,
        UiCue::Ring,
        UiCue::Scroll,
    ];

    /// The engine event the script registers this file under.
    pub fn event(self) -> &'static str {
        match self {
            UiCue::Click => "kMnuSoundClick",
            UiCue::Error => "kMnuSoundError",
            UiCue::AltX => "kUiSoundAltX",
            UiCue::Cheerio => "kUiSoundCheerio",
            UiCue::Alarm => "kUiSoundAlarm",
            UiCue::MenuOpen => "kUiSoundMenuOpen",
            UiCue::MenuClose => "kUiSoundMenuClose",
            UiCue::GotoSuccess => "kUiSoundGotoSuccess",
            UiCue::GotoFailed => "kUiSoundGotoFailed",
            UiCue::ItemTake => "kUiSoundItemTake",
            UiCue::ItemDestroy => "kUiSoundItemDestroy",
            UiCue::EquipmentDrop => "kUiSoundEquipmentDrop",
            UiCue::ScrollTake => "kUiSoundScrollTake",
            UiCue::SpellTake => "kUiSoundSpellTake",
            UiCue::SpellToBook => "kUiSoundSpellToBook",
            UiCue::SpellMem => "kUiSoundSpellMem",
            UiCue::SpellForget => "kUiSoundSpellForget",
            UiCue::PagingSpellbook => "kUiSoundPagingSpellbook",
            UiCue::RecruitUnit => "kUiSoundRecruitUnit",
            UiCue::PlaceBuilding => "kUiSoundPlaceBuilding",
            UiCue::Portal => "kUiSoundPortal",
            UiCue::PlanScrollTake => "kUiSoundPlanScrollTake",
            UiCue::PlanScrollDrop => "kUiSoundPlanScrollDrop",
            UiCue::PlanScrollPlace => "kUiSoundPlanScrollPlace",
            UiCue::PlanBuildingDrop => "kUiSoundPlanBuildingDrop",
            UiCue::QuestboxItemDrop => "kUiSoundQuestboxItemDrop",
            UiCue::RuneTake => "kUiSoundRuneTake",
            UiCue::RuneDrop => "kUiSoundRuneDrop",
            UiCue::MonumentActivate => "kUiSoundMonumentActivate",
            UiCue::MerchantHilight => "kUiSoundMerchantHilight",
            UiCue::BuildingDone => "kUiSoundBuildingDone",
            UiCue::BuildingHit => "kUiSoundBuildingHit",
            UiCue::MenuLootOpen => "kUiSoundMenuLootOpen",
            UiCue::SummonHero => "kUiSoundSummonHero",
            UiCue::SummonWorker => "kUiSoundSummonWorker",
            UiCue::LevelUp => "kUiSoundLevelUp",
            UiCue::JingleAttack => "kUiSoundJingleAttack",
            UiCue::JingleAttackAlliance => "kUiSoundJingleAttackAlliance",
            UiCue::AttackedUnit => "kUiSoundAttackedUnit",
            UiCue::AttackedHero => "kUiSoundAttackedHero",
            UiCue::EnemySpotted => "kUiSoundEnemySpotted",
            UiCue::KilledHero => "kUiSoundKilledHero",
            UiCue::PlayerBind => "kUiSoundPlayerBind",
            UiCue::Interjection => "kUiSoundInterjection",
            UiCue::SelectBuilding => "kUiSoundSelectBuilding",
            UiCue::ArmourLeather => "kUiSoundArmourLeather",
            UiCue::ArmourChain => "kUiSoundArmourChain",
            UiCue::ArmourPlate => "kUiSoundArmourPlate",
            UiCue::ArmourCloth => "kUiSoundArmourCloth",
            UiCue::ShieldWood => "kUiSoundShieldWood",
            UiCue::ShieldMetal => "kUiSoundShieldMetal",
            UiCue::WeaponSword => "kUiSoundWeaponSword",
            UiCue::WeaponMetal => "kUiSoundWeaponMetal",
            UiCue::WeaponWood => "kUiSoundWeaponWood",
            UiCue::WeaponAxe => "kUiSoundWeaponAxe",
            UiCue::Ring => "kUiSoundRing",
            UiCue::Scroll => "kUiSoundScroll",
            UiCue::BuildHouseSuccess => "kUiSoundBuildHouseSuccess",
            UiCue::BuildHouseFailed => "kUiSoundBuildHouseFailed",
            UiCue::SetRallyPointSuccess => "kUiSoundSetRallyPointSuccess",
            UiCue::SetRallyPointFailed => "kUiSoundSetRallyPointFailed",
            UiCue::CastSpellFailed => "kUiSoundCastSpellFailed",
            UiCue::StartWorkAtBuildingSuccess => "kUiSoundStartWorkAtBuildingSuccess",
            UiCue::StartWorkAtBuildingFailed => "kUiSoundStartWorkAtBuildingFailed",
            UiCue::AttackSuccess => "kUiSoundAttackSuccess",
            UiCue::AttackFailed => "kUiSoundAttackFailed",
            UiCue::AttackBuildingSuccess => "kUiSoundAttackBuildingSuccess",
            UiCue::AttackBuildingFailed => "kUiSoundAttackBuildingFailed",
            UiCue::CutTreeSuccess => "kUiSoundCutTreeSuccess",
            UiCue::CutTreeFailed => "kUiSoundCutTreeFailed",
            UiCue::CrushStoneSuccess => "kUiSoundCrushStoneSuccess",
            UiCue::CrushStoneFailed => "kUiSoundCrushStoneFailed",
            UiCue::CollectBrushWoodSuccess => "kUiSoundCollectBrushWoodSuccess",
            UiCue::CollectBrushWoodFailed => "kUiSoundCollectBrushWoodFailed",
            UiCue::CollectCoalSuccess => "kUiSoundCollectCoalSuccess",
            UiCue::CollectCoalFailed => "kUiSoundCollectCoalFailed",
            UiCue::CollectIronSuccess => "kUiSoundCollectIronSuccess",
            UiCue::CollectIronFailed => "kUiSoundCollectIronFailed",
            UiCue::FollowSuccess => "kUiSoundFollowSuccess",
            UiCue::FollowFailed => "kUiSoundFollowFailed",
            UiCue::LootSuccess => "kUiSoundLootSuccess",
            UiCue::LootFailed => "kUiSoundLootFailed",
            UiCue::RollLoamSuccess => "kUiSoundRollLoamSuccess",
            UiCue::RollLoamFailed => "kUiSoundRollLoamFailed",
            UiCue::TradeSuccess => "kUiSoundTradeSuccess",
            UiCue::TradeFailed => "kUiSoundTradeFailed",
            UiCue::TalkFailed => "kUiSoundTalkFailed",
            UiCue::TalkSuccess => "kUiSoundTalkSuccess",
            UiCue::ObjectAttackSignalTroops => "kUiSoundobject_attack_signal_troops",
            UiCue::ObjectColosseumApplause => "kUiSoundobject_colosseum_applause",
            UiCue::ObjectColosseumBoohs => "kUiSoundobject_colosseum_boohs",
            UiCue::ObjectColosseumCheers => "kUiSoundobject_colosseum_cheers",
            UiCue::ObjectDragonSpawn => "kUiSoundobject_dragon_spawn",
            UiCue::ObjectEmpyriaBard1 => "kUiSoundobject_empyria_bard_1",
            UiCue::ObjectEmpyriaBard2 => "kUiSoundobject_empyria_bard_2",
            UiCue::ObjectEmpyriaBard3 => "kUiSoundobject_empyria_bard_3",
            UiCue::ObjectEmpyriaBard4 => "kUiSoundobject_empyria_bard_4",
            UiCue::ObjectEmpyriaBazaar1 => "kUiSoundobject_empyria_bazaar_1",
            UiCue::ObjectEmpyriaBazaar2 => "kUiSoundobject_empyria_bazaar_2",
            UiCue::ObjectEmpyriaCrowd1 => "kUiSoundobject_empyria_crowd_1",
            UiCue::ObjectEmpyriaCrowd2 => "kUiSoundobject_empyria_crowd_2",
            UiCue::ObjectHowlingHeads => "kUiSoundobject_howling_heads",
            UiCue::ObjectPentacleDestroyed => "kUiSoundobject_pentacle_destroyed",
            UiCue::ObjectSacredFreedom => "kUiSoundobject_sacred_freedom",
            UiCue::ObjectStoneexplosion => "kUiSoundobject_stoneexplosion",
            UiCue::ObjectVolcanoGrumble => "kUiSoundobject_volcano_grumble",
        }
    }

    /// The sample file `SndPlayUi` returns for the event (`"sound\\" .. file`).
    pub fn name(self) -> &'static str {
        match self {
            UiCue::Click => "ui_default_click.wav",
            UiCue::Error => "ui_default_error.wav",
            UiCue::AltX => "dummy_silence.wav",
            UiCue::Cheerio => "ui_cheerio.wav",
            UiCue::Alarm => "ui_alarm.wav",
            UiCue::MenuOpen => "ui_default_open.wav",
            UiCue::MenuClose => "ui_default_close.wav",
            UiCue::GotoSuccess => "ui_default_click.wav",
            UiCue::GotoFailed => "ui_default_error.wav",
            UiCue::ItemTake => "ui_default_take.wav",
            UiCue::ItemDestroy => "ui_default_destroy_item.wav",
            UiCue::EquipmentDrop => "ui_default_drop.wav",
            UiCue::ScrollTake => "ui_plans_scroll_take.wav",
            UiCue::SpellTake => "ui_default_klick.wav",
            UiCue::SpellToBook => "ui_spellbook_write_spell.wav",
            UiCue::SpellMem => "ui_spellbook_learn_spell.wav",
            UiCue::SpellForget => "ui_spellbook_spell_forget.wav",
            UiCue::PagingSpellbook => "ui_default_paging.wav",
            UiCue::RecruitUnit => "ui_default_click.wav",
            UiCue::PlaceBuilding => "dummy_silence.wav",
            UiCue::Portal => "world_enter_portal.wav",
            UiCue::PlanScrollTake => "ui_plans_scroll_take.wav",
            UiCue::PlanScrollDrop => "ui_default_drop.wav",
            UiCue::PlanScrollPlace => "ui_plans_scroll_drop.wav",
            UiCue::PlanBuildingDrop => "ui_plans_scroll_drop.wav",
            UiCue::QuestboxItemDrop => "ui_default_drop.wav",
            UiCue::RuneTake => "ui_runeboard_rune_take.wav",
            UiCue::RuneDrop => "ui_runeboard_rune_drop.wav",
            UiCue::MonumentActivate => "ui_runeboard_rune_activate.wav",
            UiCue::MerchantHilight => "ui_default_click.wav",
            UiCue::BuildingDone => "ui_building_ready.wav",
            UiCue::BuildingHit => "dummy_silence.wav",
            UiCue::MenuLootOpen => "ui_other_lootmenu.wav",
            UiCue::SummonHero => "ui_default_click.wav",
            UiCue::SummonWorker => "ui_default_click.wav",
            UiCue::LevelUp => "ui_level_up.wav",
            UiCue::JingleAttack => "ui_jingle_attack.wav",
            UiCue::JingleAttackAlliance => "ui_jingle_attack.wav",
            UiCue::AttackedUnit => "dummy_silence.wav",
            UiCue::AttackedHero => "dummy_silence.wav",
            UiCue::EnemySpotted => "ui_lookout.wav",
            UiCue::KilledHero => "dummy_silence.wav",
            UiCue::PlayerBind => "object_bindstone_activate.wav",
            UiCue::Interjection => "ui_interjection.wav",
            UiCue::SelectBuilding => "ui_select_building.wav",
            UiCue::ArmourLeather => "ui_equipment_armour_leather.wav",
            UiCue::ArmourChain => "ui_equipment_armour_chain.wav",
            UiCue::ArmourPlate => "ui_equipment_armour_plate.wav",
            UiCue::ArmourCloth => "ui_equipment_armour_cloth.wav",
            UiCue::ShieldWood => "ui_equipment_shield_wood.wav",
            UiCue::ShieldMetal => "ui_equipment_shield_metal.wav",
            UiCue::WeaponSword => "ui_equipment_weapon_sword.wav",
            UiCue::WeaponMetal => "ui_equipment_weapon_metal.wav",
            UiCue::WeaponWood => "ui_equipment_weapon_wood.wav",
            UiCue::WeaponAxe => "ui_equipment_weapon_axe.wav",
            UiCue::Ring => "ui_equipment_ring.wav",
            UiCue::Scroll => "ui_equipment_scroll.wav",
            UiCue::BuildHouseSuccess => "ui_plans_place_building.wav",
            UiCue::BuildHouseFailed => "ui_default_error.wav",
            UiCue::SetRallyPointSuccess => "ui_place_flag.wav",
            UiCue::SetRallyPointFailed => "ui_default_error.wav",
            UiCue::CastSpellFailed => "ui_default_error.wav",
            UiCue::StartWorkAtBuildingSuccess => "ui_select_building.wav",
            UiCue::StartWorkAtBuildingFailed => "ui_default_error.wav",
            UiCue::AttackSuccess => "ui_attack_success.wav",
            UiCue::AttackFailed => "ui_default_error.wav",
            UiCue::AttackBuildingSuccess => "ui_attack_success.wav",
            UiCue::AttackBuildingFailed => "ui_default_error.wav",
            UiCue::CutTreeSuccess => "ui_cut_tree_success.wav",
            UiCue::CutTreeFailed => "ui_default_error.wav",
            UiCue::CrushStoneSuccess => "ui_crush_stone_success.wav",
            UiCue::CrushStoneFailed => "ui_default_error.wav",
            UiCue::CollectBrushWoodSuccess => "ui_default_click.wav",
            UiCue::CollectBrushWoodFailed => "ui_default_error.wav",
            UiCue::CollectCoalSuccess => "ui_collect_coal_success.wav",
            UiCue::CollectCoalFailed => "ui_default_error.wav",
            UiCue::CollectIronSuccess => "ui_collect_iron_success.wav",
            UiCue::CollectIronFailed => "ui_default_error.wav",
            UiCue::FollowSuccess => "ui_follow_success.wav",
            UiCue::FollowFailed => "ui_default_error.wav",
            UiCue::LootSuccess => "ui_default_click.wav",
            UiCue::LootFailed => "ui_default_error.wav",
            UiCue::RollLoamSuccess => "ui_default_click.wav",
            UiCue::RollLoamFailed => "ui_default_error.wav",
            UiCue::TradeSuccess => "ui_trade_success.wav",
            UiCue::TradeFailed => "ui_default_error.wav",
            UiCue::TalkFailed => "ui_default_error.wav",
            UiCue::TalkSuccess => "ui_default_click.wav",
            UiCue::ObjectAttackSignalTroops => "object_attack_signal_troops.wav",
            UiCue::ObjectColosseumApplause => "object_colosseum_applause.wav",
            UiCue::ObjectColosseumBoohs => "object_colosseum_boohs.wav",
            UiCue::ObjectColosseumCheers => "object_colosseum_cheers.wav",
            UiCue::ObjectDragonSpawn => "object_dragon_spawn.wav",
            UiCue::ObjectEmpyriaBard1 => "object_empyria_bard_1.wav",
            UiCue::ObjectEmpyriaBard2 => "object_empyria_bard_2.wav",
            UiCue::ObjectEmpyriaBard3 => "object_empyria_bard_3.wav",
            UiCue::ObjectEmpyriaBard4 => "object_empyria_bard_4.wav",
            UiCue::ObjectEmpyriaBazaar1 => "object_empyria_bazaar_1.wav",
            UiCue::ObjectEmpyriaBazaar2 => "object_empyria_bazaar_2.wav",
            UiCue::ObjectEmpyriaCrowd1 => "object_empyria_crowd_1.wav",
            UiCue::ObjectEmpyriaCrowd2 => "object_empyria_crowd_2.wav",
            UiCue::ObjectHowlingHeads => "object_howling_heads.wav",
            UiCue::ObjectPentacleDestroyed => "object_pentacle_destroyed.wav",
            UiCue::ObjectSacredFreedom => "object_sacred_freedom.wav",
            UiCue::ObjectStoneexplosion => "object_stoneexplosion.wav",
            UiCue::ObjectVolcanoGrumble => "object_volcano_grumble.wav",
        }
    }

    /// The UI event an engine `CGdsUISoundEvent` id names: a map or cutscene script calls
    /// `PlaySound{Sound = Sound<X>}` (`GdsActions.lua:1064`) -> `CGdsUISoundEvent:new(<id>)`, and
    /// the engine's UI package registers the ids (`0x0096016B..0x00960E72`): the `kMnuSound*`
    /// (`0 = none`, `1 = click`, `2 = error`) and the contiguous `kUiSound*` block
    /// (`kUiSoundFirst = 256`, `kUiSoundMax = 371`). `None` for an id no registered cue names
    /// (the two sentinels, the engine's other constants, an unknown id).
    pub fn from_id(id: u32) -> Option<UiCue> {
        let name = match id {
            1 => "kMnuSoundClick",
            2 => "kMnuSoundError",
            _ => {
                let index = usize::try_from(id.checked_sub(UI_SOUND_FIRST + 1)?).ok()?;
                *UI_SOUND_NAMES.get(index)?
            }
        };
        Self::ALL.iter().copied().find(|c| c.event() == name)
    }

    /// The sample an **accepted item move** plays, by the page the item went to
    /// (`SOUND-01-24`). The client's answer to the equip command (`0x1F4D`) switches
    /// on the answer's page byte (`0x009786C0`, the switch at `0x009788AE`) and plays one of
    /// these:
    ///
    /// | page | cue |
    /// |---|---|
    /// | 1..8 and 16 | [`UiCue::EquipmentDrop`] (`ui_default_drop.wav`) - the worn slots 2..7, the backpack's equipment page 1, the runes-carried page 16 |
    /// | 9 | [`UiCue::SpellToBook`] |
    /// | 10..15 | [`UiCue::SpellMem`] |
    /// | 17..23 | [`UiCue::RuneDrop`] |
    /// | 25 | [`UiCue::PlanScrollDrop`] |
    /// | 26..31 | [`UiCue::PlanScrollPlace`] |
    /// | 32..37 | [`UiCue::Click`] (the engine plays `kMnuSoundClick`) |
    /// | 38 | [`UiCue::QuestboxItemDrop`] |
    ///
    /// `None` for a page the switch has no case for (0, 24, 39 and above). Equipping an armour,
    /// weapon, ring or shield therefore plays `ui_default_drop.wav`, not one of the orphaned
    /// material samples in [`UiCue::EQUIPMENT`].
    pub fn move_cue(page: u8) -> Option<UiCue> {
        match page {
            1..=8 | 0x10 => Some(UiCue::EquipmentDrop),
            9 => Some(UiCue::SpellToBook),
            10..=15 => Some(UiCue::SpellMem),
            0x11..=0x17 => Some(UiCue::RuneDrop),
            0x19 => Some(UiCue::PlanScrollDrop),
            0x1A..=0x1F => Some(UiCue::PlanScrollPlace),
            0x20..=0x25 => Some(UiCue::Click),
            0x26 => Some(UiCue::QuestboxItemDrop),
            _ => None,
        }
    }

    /// The sample an **item pick-up** plays, by the item's own page (`0x009786C0`: the answer's
    /// page byte; `0x006269D0` sends the item's page as that byte). A scroll (page 8) or a plan
    /// (page 25) plays [`UiCue::ScrollTake`] (`ui_plans_scroll_take.wav`); every other item plays
    /// [`UiCue::ItemTake`] (`ui_default_take.wav`).
    pub fn take_cue(page: u8) -> UiCue {
        match page {
            8 | 0x19 => UiCue::ScrollTake,
            _ => UiCue::ItemTake,
        }
    }

    /// The sample a **character equip's answer** plays (`SOUND-01-37`): the engine's
    /// `0x009786C0` tests the answer's first byte before its page switch - a first byte other
    /// than 1 plays [`UiCue::Error`] (`kMnuSoundError`, `ui_default_error.wav`) and returns, else
    /// the destination page's sample. The character pages are the worn slots (2..7) and the
    /// backpack's equipment page (1), whose switch case is [`UiCue::EquipmentDrop`]
    /// (`ui_default_drop.wav`) either way, so an accepted move is that one cue.
    pub fn equip_answer_cue(accepted: bool) -> UiCue {
        if accepted {
            UiCue::EquipmentDrop
        } else {
            UiCue::Error
        }
    }
}

/// `kUiSoundFirst` (`0x0096016B..0x00960E72`).
const UI_SOUND_FIRST: u32 = 256;

/// The `kUiSound*` constants in registration order, `kUiSoundAltX` (257) first and
/// `kUiSoundobject_volcano_grumble` (370) last; the names are the registered constants, so
/// [`UiCue::from_id`] needs no separate value table.
const UI_SOUND_NAMES: [&str; 114] = [
    "kUiSoundAltX",
    "kUiSoundCheerio",
    "kUiSoundAlarm",
    "kUiSoundItemTake",
    "kUiSoundItemDestroy",
    "kUiSoundEquipmentDrop",
    "kUiSoundScrollTake",
    "kUiSoundSpellTake",
    "kUiSoundSpellToBook",
    "kUiSoundSpellMem",
    "kUiSoundSpellForget",
    "kUiSoundPagingSpellbook",
    "kUiSoundRecruitUnit",
    "kUiSoundPlaceBuilding",
    "kUiSoundPortal",
    "kUiSoundPlanScrollTake",
    "kUiSoundPlanScrollDrop",
    "kUiSoundPlanScrollPlace",
    "kUiSoundPlanBuildingDrop",
    "kUiSoundQuestboxItemDrop",
    "kUiSoundRuneDrop",
    "kUiSoundRuneTake",
    "kUiSoundMonumentActivate",
    "kUiSoundMerchantHilight",
    "kUiSoundMenuLootOpen",
    "kUiSoundSummonHero",
    "kUiSoundSummonWorker",
    "kUiSoundSummonUnit",
    "kUiSoundPlayerBind",
    "kUiSoundInterjection",
    "kUiSoundArmourLeather",
    "kUiSoundArmourChain",
    "kUiSoundArmourPlate",
    "kUiSoundArmourCloth",
    "kUiSoundShieldWood",
    "kUiSoundShieldMetal",
    "kUiSoundWeaponSword",
    "kUiSoundWeaponStaff",
    "kUiSoundWeaponMetal",
    "kUiSoundWeaponWood",
    "kUiSoundWeaponAxe",
    "kUiSoundRing",
    "kUiSoundScroll",
    "kUiSoundFormation",
    "kUiSoundMenuOpen",
    "kUiSoundMenuClose",
    "kUiSoundEnterPortal",
    "kUiSoundBuildingDone",
    "kUiSoundBuildingHit",
    "kUiSoundAttackedUnit",
    "kUiSoundAttackedBase",
    "kUiSoundAttackedHero",
    "kUiSoundAttackedMainchar",
    "kUiSoundKilledHero",
    "kUiSoundLevelUp",
    "kUiSoundJingleAttack",
    "kUiSoundJingleAttackAlliance",
    "kUiSoundEnemySpotted",
    "kUiSoundGotoSuccess",
    "kUiSoundGotoFailed",
    "kUiSoundBuildHouseSuccess",
    "kUiSoundBuildHouseFailed",
    "kUiSoundCastSpellSuccess",
    "kUiSoundCastSpellFailed",
    "kUiSoundSetRallyPointSuccess",
    "kUiSoundSetRallyPointFailed",
    "kUiSoundStartWorkAtBuildingSuccess",
    "kUiSoundStartWorkAtBuildingFailed",
    "kUiSoundAttackSuccess",
    "kUiSoundAttackFailed",
    "kUiSoundAttackBuildingSuccess",
    "kUiSoundAttackBuildingFailed",
    "kUiSoundCutTreeSuccess",
    "kUiSoundCutTreeFailed",
    "kUiSoundCrushStoneSuccess",
    "kUiSoundCrushStoneFailed",
    "kUiSoundCollectMithrilSuccess",
    "kUiSoundCollectMithrilFailed",
    "kUiSoundCollectBrushWoodSuccess",
    "kUiSoundCollectBrushWoodFailed",
    "kUiSoundCollectCoalSuccess",
    "kUiSoundCollectCoalFailed",
    "kUiSoundCollectIronSuccess",
    "kUiSoundCollectIronFailed",
    "kUiSoundFollowSuccess",
    "kUiSoundFollowFailed",
    "kUiSoundLootMenuOpen",
    "kUiSoundLootSuccess",
    "kUiSoundLootFailed",
    "kUiSoundRollLoamSuccess",
    "kUiSoundRollLoamFailed",
    "kUiSoundTradeSuccess",
    "kUiSoundTradeFailed",
    "kUiSoundTalkSuccess",
    "kUiSoundTalkFailed",
    "kUiSoundSelectBuilding",
    "kUiSoundobject_attack_signal_troops",
    "kUiSoundobject_colosseum_applause",
    "kUiSoundobject_colosseum_boohs",
    "kUiSoundobject_colosseum_cheers",
    "kUiSoundobject_dragon_spawn",
    "kUiSoundobject_empyria_bard_1",
    "kUiSoundobject_empyria_bard_2",
    "kUiSoundobject_empyria_bard_3",
    "kUiSoundobject_empyria_bard_4",
    "kUiSoundobject_empyria_bazaar_1",
    "kUiSoundobject_empyria_bazaar_2",
    "kUiSoundobject_empyria_crowd_1",
    "kUiSoundobject_empyria_crowd_2",
    "kUiSoundobject_howling_heads",
    "kUiSoundobject_pentacle_destroyed",
    "kUiSoundobject_sacred_freedom",
    "kUiSoundobject_stoneexplosion",
    "kUiSoundobject_volcano_grumble",
];

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_object_one_shots_resolve_by_their_gds_id() {
        // `GdsDefines.lua`: SoundAttackSignalTroops = 353 .. SoundVolcanoGrumble = 370, the ids
        // `SndTracks.lua`'s `kUiSoundobject_*` rows key.
        assert_eq!(UiCue::from_id(353), Some(UiCue::ObjectAttackSignalTroops));
        assert_eq!(UiCue::from_id(356), Some(UiCue::ObjectColosseumCheers));
        assert_eq!(UiCue::from_id(370), Some(UiCue::ObjectVolcanoGrumble));
        assert_eq!(
            UiCue::from_id(370).map(UiCue::name),
            Some("object_volcano_grumble.wav")
        );
    }

    #[test]
    fn the_ui_and_menu_events_resolve_by_id() {
        assert_eq!(UiCue::from_id(259), Some(UiCue::Alarm));
        assert_eq!(UiCue::from_id(1), Some(UiCue::Click));
        assert_eq!(UiCue::from_id(2), Some(UiCue::Error));
        // The sentinels and the unknown ids name no cue.
        assert_eq!(UiCue::from_id(0), None);
        assert_eq!(UiCue::from_id(256), None);
        assert_eq!(UiCue::from_id(371), None);
        assert_eq!(UiCue::from_id(9999), None);
    }

    #[test]
    fn the_name_table_covers_the_registered_range() {
        // kUiSoundFirst = 256, kUiSoundMax = 371: 114 registered names between the sentinels.
        assert_eq!(UI_SOUND_NAMES.len(), 114);
        assert_eq!(UI_SOUND_NAMES.first(), Some(&"kUiSoundAltX"));
        assert_eq!(
            UI_SOUND_NAMES.last(),
            Some(&"kUiSoundobject_volcano_grumble")
        );
        // Every registered name that a `UiCue` models resolves back to the same id.
        for (index, name) in UI_SOUND_NAMES.iter().enumerate() {
            let id = 257 + index as u32;
            if let Some(cue) = UiCue::ALL.iter().copied().find(|c| c.event() == *name) {
                assert_eq!(UiCue::from_id(id), Some(cue), "{name} at {id}");
            }
        }
    }

    /// The equipment rows have a file and an id but no engine trigger (SOUND-01-14): the list is
    /// the consumer's menu, and every entry resolves to a shipped name.
    #[test]
    fn the_equipment_rows_are_named_and_reachable() {
        assert_eq!(UiCue::EQUIPMENT.len(), 12);
        for cue in UiCue::EQUIPMENT {
            assert!(cue.name().ends_with(".wav"), "{cue:?}");
            assert!(cue.event().starts_with("kUiSound"), "{cue:?}");
            // Each is a distinct cue with its own file or a shared one, but never empty.
            assert!(!cue.name().is_empty());
        }
        assert!(UiCue::EQUIPMENT.contains(&UiCue::ArmourLeather));
        assert!(UiCue::EQUIPMENT.contains(&UiCue::Scroll));
    }

    /// The item-move answer's cue table (`0x009786C0`, `SOUND-01-24`): the page the
    /// item went to picks the sample. Worn slots 2..7 and the equipment page 1 are the equipment
    /// drop, the rune board is the rune drop, the spell book the write, the memory the learn.
    #[test]
    fn the_item_move_plays_the_sample_of_its_destination_page() {
        // The worn slots and the backpack's equipment page: ui_default_drop.wav.
        for page in 1..=8u8 {
            assert_eq!(UiCue::move_cue(page), Some(UiCue::EquipmentDrop), "{page}");
        }
        assert_eq!(UiCue::move_cue(0x10), Some(UiCue::EquipmentDrop));
        assert_eq!(
            UiCue::move_cue(1).map(UiCue::name),
            Some("ui_default_drop.wav")
        );
        // The spell book, the memory pages, the rune places, the plan and board pages.
        assert_eq!(UiCue::move_cue(9), Some(UiCue::SpellToBook));
        for page in 10..=15u8 {
            assert_eq!(UiCue::move_cue(page), Some(UiCue::SpellMem), "{page}");
        }
        for page in 0x11..=0x17u8 {
            assert_eq!(UiCue::move_cue(page), Some(UiCue::RuneDrop), "{page}");
        }
        assert_eq!(UiCue::move_cue(0x19), Some(UiCue::PlanScrollDrop));
        for page in 0x1A..=0x1F {
            assert_eq!(
                UiCue::move_cue(page),
                Some(UiCue::PlanScrollPlace),
                "{page}"
            );
        }
        for page in 0x20..=0x25 {
            assert_eq!(UiCue::move_cue(page), Some(UiCue::Click), "{page}");
        }
        assert_eq!(UiCue::move_cue(0x26), Some(UiCue::QuestboxItemDrop));
        // The pages the switch has no case for.
        for page in [0u8, 0x18, 0x27, 0xFF] {
            assert_eq!(UiCue::move_cue(page), None, "{page}");
        }
    }

    /// A pick-up plays the take sample of the item's own page: a scroll or a plan the scroll
    /// take, everything else the default take (`0x009786C0`'s `0x104`/`0x107`).
    #[test]
    fn a_pick_up_plays_the_take_sample_of_its_page() {
        assert_eq!(UiCue::take_cue(8), UiCue::ScrollTake);
        assert_eq!(UiCue::take_cue(0x19), UiCue::ScrollTake);
        for page in [1u8, 9, 0x10, 0x11, 0x1A, 0x20] {
            assert_eq!(UiCue::take_cue(page), UiCue::ItemTake, "{page}");
        }
        assert_eq!(UiCue::take_cue(1).name(), "ui_default_take.wav");
        assert_eq!(UiCue::take_cue(8).name(), "ui_plans_scroll_take.wav");
    }

    /// A character equip's answer plays the destination's drop sample when the move went
    /// through, and the engine's error sample when the check refused it (`0x009786C0`'s first
    /// byte; SOUND-01-37).
    #[test]
    fn the_refused_equip_answers_with_the_error_sample() {
        assert_eq!(UiCue::equip_answer_cue(true), UiCue::EquipmentDrop);
        assert_eq!(UiCue::equip_answer_cue(true).name(), "ui_default_drop.wav");
        assert_eq!(UiCue::equip_answer_cue(false), UiCue::Error);
        assert_eq!(
            UiCue::equip_answer_cue(false).name(),
            "ui_default_error.wav"
        );
        assert_ne!(
            UiCue::equip_answer_cue(true),
            UiCue::equip_answer_cue(false),
            "the refusal is heard, not the drop"
        );
    }
}
