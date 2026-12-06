// ============================================================================
// HFT IMPLEMENTATION: FLAT ARRAY + 3-LEVEL BITMAPS + BBO CACHE + COLD OVERFLOW
// ============================================================================

use std::collections::BTreeMap;
use std::ops::Bound;

use crate::interfaces::{OrderBook, Price, Quantity, Side, Update};

// Nous supportons 262,144 niveaux de prix contigus (2^18) autour de `base_price`
// en O(1) strict, avec repli froid (BTreeMap) pour les prix hors fenêtre.
const N_PRICES: usize = 262_144;
const PRICE_MASK: usize = N_PRICES - 1;

const L0_SIZE: usize = N_PRICES / 64; // 4096
const L0_MASK: usize = L0_SIZE - 1;

const L1_SIZE: usize = L0_SIZE / 64; // 64
const L1_MASK: usize = L1_SIZE - 1;

pub struct OrderBookImpl {
    base_price: Price,

    // Arrays directs pour un lookup de quantité en O(1)
    bids_qty: Vec<Quantity>,
    asks_qty: Vec<Quantity>,

    // Bitmaps hiérarchiques (Bids)
    bids_l0: Vec<u64>,
    bids_l1: Vec<u64>,
    bids_l2: u64,

    // Bitmaps hiérarchiques (Asks)
    asks_l0: Vec<u64>,
    asks_l1: Vec<u64>,
    asks_l2: u64,

    // Cache BBO en O(1)
    best_bid: Option<Price>,
    best_ask: Option<Price>,

    // Suivi des quantités et niveaux en O(1)
    total_bids: Quantity,
    total_asks: Quantity,
    bid_levels: usize,
    ask_levels: usize,

    // Repli froid pour les prix hors [base_price, base_price + N_PRICES)
    overflow_bids: BTreeMap<Price, Quantity>,
    overflow_asks: BTreeMap<Price, Quantity>,
}

impl OrderBook for OrderBookImpl {
    fn new() -> Self {
        Self {
            base_price: 0,

            bids_qty: vec![0; N_PRICES],
            asks_qty: vec![0; N_PRICES],

            bids_l0: vec![0; L0_SIZE],
            bids_l1: vec![0; L1_SIZE],
            bids_l2: 0,

            asks_l0: vec![0; L0_SIZE],
            asks_l1: vec![0; L1_SIZE],
            asks_l2: 0,

            best_bid: None,
            best_ask: None,

            total_bids: 0,
            total_asks: 0,
            bid_levels: 0,
            ask_levels: 0,

            overflow_bids: BTreeMap::new(),
            overflow_asks: BTreeMap::new(),
        }
    }

    #[inline(always)]
    fn apply_update(&mut self, update: Update) {
        match update {
            Update::Set {
                price,
                quantity,
                side,
            } => {
                if quantity == 0 {
                    self.remove_level(price, side);
                } else {
                    self.insert_level(price, quantity, side);
                }
            }
            Update::Remove { price, side } => {
                self.remove_level(price, side);
            }
        }
    }

    #[inline(always)]
    fn get_spread(&self) -> Option<Price> {
        Some(self.best_ask? - self.best_bid?)
    }

    #[inline(always)]
    fn get_best_bid(&self) -> Option<Price> {
        self.best_bid
    }

    #[inline(always)]
    fn get_best_ask(&self) -> Option<Price> {
        self.best_ask
    }

    #[inline(always)]
    fn get_quantity_at(&self, price: Price, side: Side) -> Option<Quantity> {
        if let Some(diff) = price.checked_sub(self.base_price) {
            let p = diff as usize;
            let opt = match side {
                Side::Bid => self.bids_qty.get(p).copied(),
                Side::Ask => self.asks_qty.get(p).copied(),
            };
            if let Some(qty) = opt {
                return if qty > 0 { Some(qty) } else { None };
            }
        }
        self.get_overflow_quantity_at(price, side)
    }

    fn get_top_levels(&self, side: Side, n: usize) -> Vec<(Price, Quantity)> {
        if n == 0 {
            return Vec::new();
        }
        let max_p = self.max_bitmap_price();

        match side {
            Side::Bid => {
                let cap = n.min(self.bid_levels);
                let mut res = Vec::with_capacity(cap);
                if cap == 0 {
                    return res;
                }

                for (&p, &q) in self
                    .overflow_bids
                    .range((Bound::Excluded(max_p), Bound::Unbounded))
                    .rev()
                {
                    res.push((p, q));
                    if res.len() == cap {
                        return res;
                    }
                }

                let mut l2 = self.bids_l2;
                while l2 != 0 && res.len() < cap {
                    let idx2 = 63 - l2.leading_zeros() as usize;
                    let mut l1 = self.bids_l1[idx2];

                    while l1 != 0 && res.len() < cap {
                        let idx1 = 63 - l1.leading_zeros() as usize;
                        let mut l0 = self.bids_l0[idx2 * 64 + idx1];

                        while l0 != 0 && res.len() < cap {
                            let idx0 = 63 - l0.leading_zeros() as usize;
                            let p = idx2 * 4096 + idx1 * 64 + idx0;

                            res.push((self.base_price + p as Price, self.bids_qty[p]));
                            l0 &= !(1 << idx0);
                        }
                        l1 &= !(1 << idx1);
                    }
                    l2 &= !(1 << idx2);
                }

                for (&p, &q) in self.overflow_bids.range(..self.base_price).rev() {
                    if res.len() == cap {
                        break;
                    }
                    res.push((p, q));
                }

                res
            }
            Side::Ask => {
                let cap = n.min(self.ask_levels);
                let mut res = Vec::with_capacity(cap);
                if cap == 0 {
                    return res;
                }

                for (&p, &q) in self.overflow_asks.range(..self.base_price) {
                    res.push((p, q));
                    if res.len() == cap {
                        return res;
                    }
                }

                let mut l2 = self.asks_l2;
                while l2 != 0 && res.len() < cap {
                    let idx2 = l2.trailing_zeros() as usize;
                    let mut l1 = self.asks_l1[idx2];

                    while l1 != 0 && res.len() < cap {
                        let idx1 = l1.trailing_zeros() as usize;
                        let mut l0 = self.asks_l0[idx2 * 64 + idx1];

                        while l0 != 0 && res.len() < cap {
                            let idx0 = l0.trailing_zeros() as usize;
                            let p = idx2 * 4096 + idx1 * 64 + idx0;

                            res.push((self.base_price + p as Price, self.asks_qty[p]));
                            l0 &= !(1 << idx0);
                        }
                        l1 &= !(1 << idx1);
                    }
                    l2 &= !(1 << idx2);
                }

                for (&p, &q) in self
                    .overflow_asks
                    .range((Bound::Excluded(max_p), Bound::Unbounded))
                {
                    if res.len() == cap {
                        break;
                    }
                    res.push((p, q));
                }

                res
            }
        }
    }

    #[inline(always)]
    fn get_total_quantity(&self, side: Side) -> Quantity {
        match side {
            Side::Bid => self.total_bids,
            Side::Ask => self.total_asks,
        }
    }
}

impl OrderBookImpl {
    #[inline(always)]
    fn price_to_index(&self, price: Price) -> Option<usize> {
        let diff = price.checked_sub(self.base_price)?;
        if diff >= 0 {
            let p = diff as usize;
            if p < N_PRICES {
                return Some(p & PRICE_MASK);
            }
        }
        None
    }

    #[inline(always)]
    fn max_bitmap_price(&self) -> Price {
        self.base_price + (N_PRICES as Price - 1)
    }

    #[cold]
    fn maybe_recenter(&mut self, price: Price) -> Option<usize> {
        if self.bid_levels == 0 && self.ask_levels == 0 {
            let half = (N_PRICES / 2) as Price;
            let max_base = i64::MAX - (N_PRICES as Price - 1);
            self.base_price = price.saturating_sub(half).min(max_base);
            return self.price_to_index(price);
        }
        None
    }

    #[cold]
    fn get_overflow_quantity_at(&self, price: Price, side: Side) -> Option<Quantity> {
        match side {
            Side::Bid => self.overflow_bids.get(&price).copied(),
            Side::Ask => self.overflow_asks.get(&price).copied(),
        }
    }

    #[inline(always)]
    fn set_bitmap_bit(l0: &mut [u64], l1: &mut [u64], l2: &mut u64, p: usize) {
        let bit0 = p & 63;
        let word0 = (p >> 6) & L0_MASK;
        let bit1 = word0 & 63;
        let word1 = (word0 >> 6) & L1_MASK;
        l0[word0] |= 1 << bit0;
        l1[word1] |= 1 << bit1;
        *l2 |= 1 << word1;
    }

    #[inline(always)]
    fn clear_bitmap_bit(l0: &mut [u64], l1: &mut [u64], l2: &mut u64, p: usize) {
        let bit0 = p & 63;
        let word0 = (p >> 6) & L0_MASK;
        let bit1 = word0 & 63;
        let word1 = (word0 >> 6) & L1_MASK;
        l0[word0] &= !(1 << bit0);
        if l0[word0] == 0 {
            l1[word1] &= !(1 << bit1);
            if l1[word1] == 0 {
                *l2 &= !(1 << word1);
            }
        }
    }

    #[inline(always)]
    fn write_bitmap(&mut self, p: usize, price: Price, qty: Quantity, side: Side) {
        match side {
            Side::Bid => {
                if let Some(slot) = self.bids_qty.get_mut(p) {
                    let old_qty = *slot;
                    *slot = qty;
                    self.total_bids = self.total_bids - old_qty + qty;
                    if old_qty == 0 {
                        self.bid_levels += 1;
                        Self::set_bitmap_bit(&mut self.bids_l0, &mut self.bids_l1, &mut self.bids_l2, p);
                    }
                    if self.best_bid.is_none_or(|b| price > b) {
                        self.best_bid = Some(price);
                    }
                }
            }
            Side::Ask => {
                if let Some(slot) = self.asks_qty.get_mut(p) {
                    let old_qty = *slot;
                    *slot = qty;
                    self.total_asks = self.total_asks - old_qty + qty;
                    if old_qty == 0 {
                        self.ask_levels += 1;
                        Self::set_bitmap_bit(&mut self.asks_l0, &mut self.asks_l1, &mut self.asks_l2, p);
                    }
                    if self.best_ask.is_none_or(|a| price < a) {
                        self.best_ask = Some(price);
                    }
                }
            }
        }
    }

    #[inline(always)]
    fn insert_level(&mut self, price: Price, qty: Quantity, side: Side) {
        if let Some(diff) = price.checked_sub(self.base_price) {
            let p = diff as usize;
            if p < N_PRICES {
                self.write_bitmap(p, price, qty, side);
                return;
            }
        }
        self.insert_slow(price, qty, side);
    }

    #[cold]
    fn insert_slow(&mut self, price: Price, qty: Quantity, side: Side) {
        if let Some(p) = self.maybe_recenter(price) {
            self.write_bitmap(p, price, qty, side);
        } else {
            self.insert_overflow(price, qty, side);
        }
    }

    #[cold]
    fn insert_overflow(&mut self, price: Price, qty: Quantity, side: Side) {
        match side {
            Side::Bid => {
                let old = self.overflow_bids.insert(price, qty).unwrap_or(0);
                self.total_bids = self.total_bids - old + qty;
                if old == 0 {
                    self.bid_levels += 1;
                }
                if self.best_bid.is_none_or(|b| price > b) {
                    self.best_bid = Some(price);
                }
            }
            Side::Ask => {
                let old = self.overflow_asks.insert(price, qty).unwrap_or(0);
                self.total_asks = self.total_asks - old + qty;
                if old == 0 {
                    self.ask_levels += 1;
                }
                if self.best_ask.is_none_or(|a| price < a) {
                    self.best_ask = Some(price);
                }
            }
        }
    }

    #[inline(always)]
    fn remove_level(&mut self, price: Price, side: Side) {
        let Some(p) = self.price_to_index(price) else {
            self.remove_overflow(price, side);
            return;
        };

        match side {
            Side::Bid => {
                let Some(slot) = self.bids_qty.get_mut(p) else {
                    return;
                };
                let old_qty = *slot;
                if old_qty == 0 {
                    return;
                }

                self.total_bids -= old_qty;
                self.bid_levels -= 1;
                *slot = 0;

                Self::clear_bitmap_bit(&mut self.bids_l0, &mut self.bids_l1, &mut self.bids_l2, p);

                if self.best_bid == Some(price) {
                    self.best_bid = self.recompute_best_bid();
                }
            }
            Side::Ask => {
                let Some(slot) = self.asks_qty.get_mut(p) else {
                    return;
                };
                let old_qty = *slot;
                if old_qty == 0 {
                    return;
                }

                self.total_asks -= old_qty;
                self.ask_levels -= 1;
                *slot = 0;

                Self::clear_bitmap_bit(&mut self.asks_l0, &mut self.asks_l1, &mut self.asks_l2, p);

                if self.best_ask == Some(price) {
                    self.best_ask = self.recompute_best_ask();
                }
            }
        }
    }

    #[cold]
    fn remove_overflow(&mut self, price: Price, side: Side) {
        match side {
            Side::Bid => {
                let Some(old) = self.overflow_bids.remove(&price) else {
                    return;
                };
                self.total_bids -= old;
                self.bid_levels -= 1;
                if self.best_bid == Some(price) {
                    self.best_bid = self.recompute_best_bid();
                }
            }
            Side::Ask => {
                let Some(old) = self.overflow_asks.remove(&price) else {
                    return;
                };
                self.total_asks -= old;
                self.ask_levels -= 1;
                if self.best_ask == Some(price) {
                    self.best_ask = self.recompute_best_ask();
                }
            }
        }
    }

    #[inline]
    fn recompute_best_bid(&self) -> Option<Price> {
        if self.bid_levels == 0 {
            return None;
        }
        let max_p = self.max_bitmap_price();
        if let Some((&p, _)) = self
            .overflow_bids
            .range((Bound::Excluded(max_p), Bound::Unbounded))
            .next_back()
        {
            return Some(p);
        }
        if self.bids_l2 != 0 {
            let idx2 = 63 - self.bids_l2.leading_zeros() as usize;
            let idx1 = 63 - self.bids_l1[idx2].leading_zeros() as usize;
            let idx0 = 63 - self.bids_l0[idx2 * 64 + idx1].leading_zeros() as usize;
            let p = idx2 * 4096 + idx1 * 64 + idx0;
            return Some(self.base_price + p as Price);
        }
        self.overflow_bids
            .range(..self.base_price)
            .next_back()
            .map(|(&p, _)| p)
    }

    #[inline]
    fn recompute_best_ask(&self) -> Option<Price> {
        if self.ask_levels == 0 {
            return None;
        }
        if let Some((&p, _)) = self.overflow_asks.range(..self.base_price).next() {
            return Some(p);
        }
        if self.asks_l2 != 0 {
            let idx2 = self.asks_l2.trailing_zeros() as usize;
            let idx1 = self.asks_l1[idx2].trailing_zeros() as usize;
            let idx0 = self.asks_l0[idx2 * 64 + idx1].trailing_zeros() as usize;
            let p = idx2 * 4096 + idx1 * 64 + idx0;
            return Some(self.base_price + p as Price);
        }
        let max_p = self.max_bitmap_price();
        self.overflow_asks
            .range((Bound::Excluded(max_p), Bound::Unbounded))
            .next()
            .map(|(&p, _)| p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_no_aliasing_and_negative_prices() {
        let mut ob = OrderBookImpl::new();

        // Prices separated by N_PRICES (262_144) must NOT alias
        ob.apply_update(Update::Set { price: 0, quantity: 10, side: Side::Bid });
        ob.apply_update(Update::Set { price: 262_144, quantity: 20, side: Side::Bid });
        ob.apply_update(Update::Set { price: -1, quantity: 30, side: Side::Bid });

        assert_eq!(ob.get_quantity_at(0, Side::Bid), Some(10));
        assert_eq!(ob.get_quantity_at(262_144, Side::Bid), Some(20));
        assert_eq!(ob.get_quantity_at(-1, Side::Bid), Some(30));
        assert_eq!(ob.get_best_bid(), Some(262_144));
        assert_eq!(ob.get_total_quantity(Side::Bid), 60);
        assert_eq!(
            ob.get_top_levels(Side::Bid, usize::MAX),
            vec![(262_144, 20), (0, 10), (-1, 30)]
        );

        // Removing 262_144 exposes 0, then -1
        ob.apply_update(Update::Remove { price: 262_144, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), Some(0));
        ob.apply_update(Update::Remove { price: 0, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), Some(-1));
        ob.apply_update(Update::Remove { price: -1, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), None);
        assert_eq!(ob.get_total_quantity(Side::Bid), 0);
    }

    #[test]
    fn test_recenter_and_overflow_safety() {
        let mut ob = OrderBookImpl::new();

        // Empty book recenters around large prices
        ob.apply_update(Update::Set { price: 10_000_000, quantity: 100, side: Side::Ask });
        ob.apply_update(Update::Set { price: 9_999_900, quantity: 50, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), Some(9_999_900));
        assert_eq!(ob.get_best_ask(), Some(10_000_000));
        assert_eq!(ob.get_spread(), Some(100));

        // Update existing quantity near u64::MAX without intermediate overflow
        ob.apply_update(Update::Set {
            price: 10_000_000,
            quantity: u64::MAX - 10,
            side: Side::Ask,
        });
        ob.apply_update(Update::Set {
            price: 10_000_000,
            quantity: u64::MAX - 5,
            side: Side::Ask,
        });
        assert_eq!(ob.get_total_quantity(Side::Ask), u64::MAX - 5);

        // Extreme i64 boundaries
        ob.apply_update(Update::Set { price: i64::MAX, quantity: 1, side: Side::Ask });
        ob.apply_update(Update::Set { price: i64::MIN, quantity: 2, side: Side::Bid });
        assert_eq!(ob.get_best_ask(), Some(10_000_000));
        assert_eq!(ob.get_best_bid(), Some(9_999_900));
        assert_eq!(
            ob.get_top_levels(Side::Ask, 10),
            vec![(10_000_000, u64::MAX - 5), (i64::MAX, 1)]
        );
        assert_eq!(
            ob.get_top_levels(Side::Bid, 10),
            vec![(9_999_900, 50), (i64::MIN, 2)]
        );

        // Removing asks and bids across bitmap and overflow
        ob.apply_update(Update::Remove { price: 10_000_000, side: Side::Ask });
        assert_eq!(ob.get_best_ask(), Some(i64::MAX));
        ob.apply_update(Update::Remove { price: i64::MAX, side: Side::Ask });
        assert_eq!(ob.get_best_ask(), None);

        ob.apply_update(Update::Remove { price: 9_999_900, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), Some(i64::MIN));
        ob.apply_update(Update::Remove { price: i64::MIN, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), None);
    }
}
