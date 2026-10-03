//! What can be bought, and for how much.
//!
//! Compiled in for now. Prices are served from here and charged from here, so
//! the client never tells the server what something costs. Moving this into
//! the config document is a change to this module alone.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Striker,
    Board,
    CoinSet,
}

/// Where an item is worn. `coins` is the slot a `coin_set` goes in; the names
/// differ because api.md names the slot for what it styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    Striker,
    Board,
    Coins,
}

impl Slot {
    pub const ALL: [Slot; 3] = [Slot::Striker, Slot::Board, Slot::Coins];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Slot::Striker => "striker",
            Slot::Board => "board",
            Slot::Coins => "coins",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|slot| slot.as_str() == value)
    }
}

impl Kind {
    #[must_use]
    pub const fn slot(self) -> Slot {
        match self {
            Kind::Striker => Slot::Striker,
            Kind::Board => Slot::Board,
            Kind::CoinSet => Slot::Coins,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Item {
    pub id: &'static str,
    pub kind: Kind,
    pub name: &'static str,
    pub price_coins: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Grants {
    pub coins: i64,
    pub room_cards: i64,
    pub items: Vec<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IapProduct {
    pub product_id: &'static str,
    pub grants: Grants,
}

/// Every item the shop sells. The free ones are what every account starts
/// with and has equipped, so there is always something in each slot.
///
/// Nothing progression awards is sold here: level cosmetics are earned-only
/// (the overhaul's §4), and a player who had bought one would reach its level
/// and be granted what they already own.
pub const ITEMS: [Item; 8] = [
    Item {
        id: "striker.classic",
        kind: Kind::Striker,
        name: "Classic",
        price_coins: 0,
    },
    Item {
        id: "striker.ember",
        kind: Kind::Striker,
        name: "Ember",
        price_coins: 500,
    },
    Item {
        id: "striker.frost",
        kind: Kind::Striker,
        name: "Frost",
        price_coins: 750,
    },
    Item {
        id: "striker.royal",
        kind: Kind::Striker,
        name: "Royal",
        price_coins: 1500,
    },
    Item {
        id: "board.classic",
        kind: Kind::Board,
        name: "Classic",
        price_coins: 0,
    },
    Item {
        id: "board.midnight",
        kind: Kind::Board,
        name: "Midnight",
        price_coins: 1200,
    },
    Item {
        id: "coins.classic",
        kind: Kind::CoinSet,
        name: "Classic",
        price_coins: 0,
    },
    Item {
        id: "coins.neon",
        kind: Kind::CoinSet,
        name: "Neon",
        price_coins: 900,
    },
];

/// One room card, in coins, when bought from the shop.
pub const ROOM_CARD_PRICE_COINS: i64 = 100;

/// The most room cards one shop request may buy. A typo of 10 000 should be
/// refused, not answered with a very large bill.
pub const MAX_ROOM_CARDS_PER_PURCHASE: i64 = 50;

#[must_use]
pub fn iap_products() -> Vec<IapProduct> {
    let coins = |product_id, coins| IapProduct {
        product_id,
        grants: Grants {
            coins,
            room_cards: 0,
            items: Vec::new(),
        },
    };
    let cards = |product_id, room_cards| IapProduct {
        product_id,
        grants: Grants {
            coins: 0,
            room_cards,
            items: Vec::new(),
        },
    };
    vec![
        coins("coins_1000", 1_000),
        coins("coins_5500", 5_500),
        coins("coins_12000", 12_000),
        cards("room_cards_5", 5),
        cards("room_cards_20", 20),
    ]
}

#[must_use]
pub fn item(id: &str) -> Option<&'static Item> {
    ITEMS.iter().find(|item| item.id == id)
}

#[must_use]
pub fn iap_product(product_id: &str) -> Option<IapProduct> {
    iap_products()
        .into_iter()
        .find(|p| p.product_id == product_id)
}

/// Where a cosmetic is worn: a shop item, an item carrom-core's progression
/// table lists (level, career and ranked prizes), or a Journey chapter's
/// board, which journey.json names and no item table lists. `None` for
/// anything else.
#[must_use]
pub fn wearable_slot(id: &str) -> Option<Slot> {
    if let Some(item) = item(id) {
        return Some(item.kind.slot());
    }
    if let Some(item) = carrom_core::progression::table().item(id) {
        return match item.kind.as_str() {
            "striker" => Some(Slot::Striker),
            "board" => Some(Slot::Board),
            "coin_set" => Some(Slot::Coins),
            _ => None,
        };
    }
    carrom_core::challenge::journey()
        .chapters
        .iter()
        .any(|c| c.board == id)
        .then_some(Slot::Board)
}

/// The free item for each slot: owned and equipped from the first sign-in.
#[must_use]
pub fn starter(slot: Slot) -> &'static Item {
    ITEMS
        .iter()
        .find(|item| item.kind.slot() == slot && item.price_coins == 0)
        .expect("every slot has a free starter item")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_starter_catalog_has_the_promised_shape() {
        let count = |kind| ITEMS.iter().filter(|i| i.kind == kind).count();
        assert_eq!(count(Kind::Striker), 4, "four strikers");
        assert_eq!(count(Kind::Board), 2, "two boards");
        assert_eq!(count(Kind::CoinSet), 2, "two coin sets");
        let products = iap_products();
        assert_eq!(
            products.iter().filter(|p| p.grants.coins > 0).count(),
            3,
            "three coin packs"
        );
        assert_eq!(
            products.iter().filter(|p| p.grants.room_cards > 0).count(),
            2,
            "two room-card packs"
        );
    }

    #[test]
    fn every_slot_has_exactly_one_free_starter() {
        for slot in Slot::ALL {
            let free = ITEMS
                .iter()
                .filter(|i| i.kind.slot() == slot && i.price_coins == 0)
                .count();
            assert_eq!(
                free, 1,
                "{slot:?} needs one starter, or a new account has nothing to equip"
            );
        }
    }

    #[test]
    fn item_ids_are_unique() {
        let mut ids: Vec<_> = ITEMS.iter().map(|i| i.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(
            ids.len(),
            ITEMS.len(),
            "a duplicate id would make ownership ambiguous"
        );
    }

    /// Every cosmetic progression can grant: the progression table's items
    /// (which carrom-core checks every reward against) and the chapter
    /// boards journey.json names.
    fn awarded() -> Vec<String> {
        let mut ids: Vec<String> = carrom_core::progression::table()
            .items
            .keys()
            .cloned()
            .collect();
        ids.extend(
            carrom_core::challenge::journey()
                .chapters
                .iter()
                .map(|c| c.board.clone()),
        );
        ids
    }

    #[test]
    fn the_shop_sells_nothing_progression_awards() {
        for id in awarded() {
            assert!(
                item(&id).is_none(),
                "{id} is a progression reward and also for sale: a buyer would later be \
                 granted what they own, and earned-only cosmetics would be bought"
            );
        }
    }

    #[test]
    fn every_cosmetic_progression_awards_can_be_worn() {
        for id in awarded() {
            assert!(
                wearable_slot(&id).is_some(),
                "{id} can be granted, so /shop/equip must know its slot"
            );
        }
        assert_eq!(
            wearable_slot("board.mumbai"),
            Some(Slot::Board),
            "a chapter board is a board"
        );
        assert_eq!(wearable_slot("board.nowhere"), None);
    }
}
