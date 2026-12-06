use std::collections::BTreeMap;

use crate::interfaces::{OrderBook, Price, Quantity, Side, Update};

const MAX_PRICE: usize = 1_000_000;

pub struct OrderBookImpl {
    bids_qty: Vec<Quantity>,
    asks_qty: Vec<Quantity>,

    best_bid: Option<Price>,
    best_ask: Option<Price>,

    total_bids: Quantity,
    total_asks: Quantity,

    bid_levels: usize,
    ask_levels: usize,

    overflow_bids: BTreeMap<Price, Quantity>,
    overflow_asks: BTreeMap<Price, Quantity>,
}

impl OrderBook for OrderBookImpl {
    fn new() -> Self {
        Self {
            bids_qty: vec![0; MAX_PRICE],
            asks_qty: vec![0; MAX_PRICE],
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
    fn get_best_bid(&self) -> Option<Price> {
        self.best_bid
    }

    #[inline(always)]
    fn get_best_ask(&self) -> Option<Price> {
        self.best_ask
    }

    #[inline(always)]
    fn get_spread(&self) -> Option<Price> {
        Some(self.best_ask? - self.best_bid?)
    }

    #[inline(always)]
    fn get_quantity_at(&self, price: Price, side: Side) -> Option<Quantity> {
        let p = price as usize;
        let qty = match side {
            Side::Bid => match self.bids_qty.get(p) {
                Some(&q) => q,
                None => return self.overflow_bids.get(&price).copied(),
            },
            Side::Ask => match self.asks_qty.get(p) {
                Some(&q) => q,
                None => return self.overflow_asks.get(&price).copied(),
            },
        };
        if qty > 0 {
            Some(qty)
        } else {
            None
        }
    }

    fn get_top_levels(&self, side: Side, n: usize) -> Vec<(Price, Quantity)> {
        if n == 0 {
            return Vec::new();
        }
        match side {
            Side::Bid => {
                let cap = n.min(self.bid_levels);
                let mut res = Vec::with_capacity(cap);
                if cap == 0 {
                    return res;
                }

                for (&p, &q) in self.overflow_bids.range((MAX_PRICE as Price)..).rev() {
                    res.push((p, q));
                    if res.len() == cap {
                        return res;
                    }
                }

                if let Some(best) = self.best_bid {
                    if best >= 0 {
                        let top = (best as usize).min(MAX_PRICE - 1);
                        for (idx, &q) in self.bids_qty[..=top].iter().enumerate().rev() {
                            if q > 0 {
                                res.push((idx as Price, q));
                                if res.len() == cap {
                                    return res;
                                }
                            }
                        }
                    }
                }

                for (&p, &q) in self.overflow_bids.range(..0).rev() {
                    res.push((p, q));
                    if res.len() == cap {
                        return res;
                    }
                }

                res
            }
            Side::Ask => {
                let cap = n.min(self.ask_levels);
                let mut res = Vec::with_capacity(cap);
                if cap == 0 {
                    return res;
                }

                for (&p, &q) in self.overflow_asks.range(..0) {
                    res.push((p, q));
                    if res.len() == cap {
                        return res;
                    }
                }

                if let Some(best) = self.best_ask {
                    if best < MAX_PRICE as Price {
                        let start = best.max(0) as usize;
                        for (offset, &q) in self.asks_qty[start..].iter().enumerate() {
                            if q > 0 {
                                res.push(((start + offset) as Price, q));
                                if res.len() == cap {
                                    return res;
                                }
                            }
                        }
                    }
                }

                for (&p, &q) in self.overflow_asks.range((MAX_PRICE as Price)..) {
                    res.push((p, q));
                    if res.len() == cap {
                        return res;
                    }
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
    fn insert_level(&mut self, price: Price, quantity: Quantity, side: Side) {
        let p = price as usize;
        match side {
            Side::Bid => {
                if let Some(slot) = self.bids_qty.get_mut(p) {
                    let old = *slot;
                    *slot = quantity;
                    self.total_bids = self.total_bids - old + quantity;
                    if old == 0 {
                        self.bid_levels += 1;
                    }
                    if self.best_bid.is_none_or(|b| price > b) {
                        self.best_bid = Some(price);
                    }
                } else {
                    self.insert_overflow(price, quantity, Side::Bid);
                }
            }
            Side::Ask => {
                if let Some(slot) = self.asks_qty.get_mut(p) {
                    let old = *slot;
                    *slot = quantity;
                    self.total_asks = self.total_asks - old + quantity;
                    if old == 0 {
                        self.ask_levels += 1;
                    }
                    if self.best_ask.is_none_or(|a| price < a) {
                        self.best_ask = Some(price);
                    }
                } else {
                    self.insert_overflow(price, quantity, Side::Ask);
                }
            }
        }
    }

    #[cold]
    fn insert_overflow(&mut self, price: Price, quantity: Quantity, side: Side) {
        match side {
            Side::Bid => {
                let old = self.overflow_bids.insert(price, quantity).unwrap_or(0);
                self.total_bids = self.total_bids - old + quantity;
                if old == 0 {
                    self.bid_levels += 1;
                }
                if self.best_bid.is_none_or(|b| price > b) {
                    self.best_bid = Some(price);
                }
            }
            Side::Ask => {
                let old = self.overflow_asks.insert(price, quantity).unwrap_or(0);
                self.total_asks = self.total_asks - old + quantity;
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
        let p = price as usize;
        match side {
            Side::Bid => {
                if let Some(slot) = self.bids_qty.get_mut(p) {
                    let old = *slot;
                    if old == 0 {
                        return;
                    }
                    *slot = 0;
                    self.total_bids -= old;
                    self.bid_levels -= 1;
                    if self.best_bid == Some(price) {
                        self.recompute_best_bid_from(p);
                    }
                } else {
                    self.remove_overflow(price, Side::Bid);
                }
            }
            Side::Ask => {
                if let Some(slot) = self.asks_qty.get_mut(p) {
                    let old = *slot;
                    if old == 0 {
                        return;
                    }
                    *slot = 0;
                    self.total_asks -= old;
                    self.ask_levels -= 1;
                    if self.best_ask == Some(price) {
                        self.recompute_best_ask_from(p);
                    }
                } else {
                    self.remove_overflow(price, Side::Ask);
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
                    if let Some((&p, _)) = self.overflow_bids.range((MAX_PRICE as Price)..).next_back() {
                        self.best_bid = Some(p);
                    } else {
                        self.recompute_best_bid_from(MAX_PRICE);
                    }
                }
            }
            Side::Ask => {
                let Some(old) = self.overflow_asks.remove(&price) else {
                    return;
                };
                self.total_asks -= old;
                self.ask_levels -= 1;
                if self.best_ask == Some(price) {
                    if let Some((&p, _)) = self.overflow_asks.range(..0).next() {
                        self.best_ask = Some(p);
                    } else {
                        self.recompute_best_ask_from(0);
                    }
                }
            }
        }
    }

    #[inline]
    fn recompute_best_bid_from(&mut self, upper_exclusive: usize) {
        if self.bid_levels == 0 {
            self.best_bid = None;
            return;
        }
        for (idx, &q) in self.bids_qty[..upper_exclusive].iter().enumerate().rev() {
            if q > 0 {
                self.best_bid = Some(idx as Price);
                return;
            }
        }
        self.best_bid = self.overflow_bids.range(..0).next_back().map(|(&p, _)| p);
    }

    #[inline]
    fn recompute_best_ask_from(&mut self, lower_inclusive: usize) {
        if self.ask_levels == 0 {
            self.best_ask = None;
            return;
        }
        for (offset, &q) in self.asks_qty[lower_inclusive..].iter().enumerate() {
            if q > 0 {
                self.best_ask = Some((lower_inclusive + offset) as Price);
                return;
            }
        }
        self.best_ask = self
            .overflow_asks
            .range((MAX_PRICE as Price)..)
            .next()
            .map(|(&p, _)| p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_zero_negative_and_overflow_prices() {
        let mut ob = OrderBookImpl::new();

        assert_eq!(ob.get_best_bid(), None);
        assert_eq!(ob.get_best_ask(), None);
        assert_eq!(ob.get_spread(), None);
        assert_eq!(ob.get_total_quantity(Side::Bid), 0);
        assert_eq!(ob.get_total_quantity(Side::Ask), 0);

        // Price 0 bid must work (used to collide with sentinel 0)
        ob.apply_update(Update::Set { price: 0, quantity: 50, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), Some(0));
        assert_eq!(ob.get_quantity_at(0, Side::Bid), Some(50));

        // Negative prices and >= MAX_PRICE
        ob.apply_update(Update::Set { price: -10, quantity: 30, side: Side::Bid });
        ob.apply_update(Update::Set { price: 1_500_000, quantity: 70, side: Side::Ask });
        ob.apply_update(Update::Set { price: 10, quantity: 20, side: Side::Ask });

        assert_eq!(ob.get_best_bid(), Some(0));
        assert_eq!(ob.get_best_ask(), Some(10));
        assert_eq!(ob.get_spread(), Some(10));
        assert_eq!(ob.get_total_quantity(Side::Bid), 80);
        assert_eq!(ob.get_total_quantity(Side::Ask), 90);
        assert_eq!(ob.get_top_levels(Side::Bid, 10), vec![(0, 50), (-10, 30)]);
        assert_eq!(ob.get_top_levels(Side::Ask, 10), vec![(10, 20), (1_500_000, 70)]);

        // Removing best bid 0 falls back to -10
        ob.apply_update(Update::Remove { price: 0, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), Some(-10));
        assert_eq!(ob.get_total_quantity(Side::Bid), 30);

        // Removing -10 empties bids
        ob.apply_update(Update::Set { price: -10, quantity: 0, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), None);
        assert_eq!(ob.get_spread(), None);
        assert_eq!(ob.get_top_levels(Side::Bid, usize::MAX), vec![]);

        // Removing non-existent price is a no-op
        ob.apply_update(Update::Remove { price: 123, side: Side::Bid });
        ob.apply_update(Update::Remove { price: -999, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), None);

        // Removing best ask 10 falls back to overflow 1_500_000, then empties asks
        ob.apply_update(Update::Remove { price: 10, side: Side::Ask });
        assert_eq!(ob.get_best_ask(), Some(1_500_000));
        assert_eq!(ob.get_total_quantity(Side::Ask), 70);
        ob.apply_update(Update::Remove { price: 1_500_000, side: Side::Ask });
        assert_eq!(ob.get_best_ask(), None);
        assert_eq!(ob.get_total_quantity(Side::Ask), 0);
        assert_eq!(ob.get_top_levels(Side::Ask, 10), vec![]);
    }

    #[test]
    fn test_top_levels_and_overflow_ordering() {
        let mut ob = OrderBookImpl::new();

        ob.apply_update(Update::Set { price: -5, quantity: 10, side: Side::Bid });
        ob.apply_update(Update::Set { price: 500, quantity: 20, side: Side::Bid });
        ob.apply_update(Update::Set { price: 1_000_000, quantity: 30, side: Side::Bid });
        ob.apply_update(Update::Set { price: 2_000_000, quantity: 40, side: Side::Bid });

        assert_eq!(ob.get_best_bid(), Some(2_000_000));
        assert_eq!(
            ob.get_top_levels(Side::Bid, 3),
            vec![(2_000_000, 40), (1_000_000, 30), (500, 20)]
        );
        assert_eq!(
            ob.get_top_levels(Side::Bid, usize::MAX),
            vec![(2_000_000, 40), (1_000_000, 30), (500, 20), (-5, 10)]
        );

        // Update existing level and check total_quantity without intermediate overflow
        ob.apply_update(Update::Set { price: 500, quantity: u64::MAX - 100, side: Side::Bid });
        ob.apply_update(Update::Set { price: 500, quantity: u64::MAX - 90, side: Side::Bid });
        assert_eq!(ob.get_total_quantity(Side::Bid), u64::MAX - 10);

        // Removing top overflow falls back into overflow then array
        ob.apply_update(Update::Remove { price: 2_000_000, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), Some(1_000_000));
        ob.apply_update(Update::Remove { price: 1_000_000, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), Some(500));
        ob.apply_update(Update::Remove { price: 500, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), Some(-5));
        ob.apply_update(Update::Remove { price: -5, side: Side::Bid });
        assert_eq!(ob.get_best_bid(), None);
        assert_eq!(ob.get_total_quantity(Side::Bid), 0);
    }
}
