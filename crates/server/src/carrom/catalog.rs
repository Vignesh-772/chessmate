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

/// Every item. The free ones are what every account starts with and has
/// equipped, so there is always something in each slot.
pub const ITEMS: [Item; 10] = [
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
        id: "board.teak",
        kind: Kind::Board,
        name: "Teak",
        price_coins: 800,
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
        id: "coins.marble",
        kind: Kind::CoinSet,
        name: "Marble",
        price_coins: 600,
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
        assert_eq!(count(Kind::Board), 3, "three boards");
        assert_eq!(count(Kind::CoinSet), 3, "three coin sets");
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
}
