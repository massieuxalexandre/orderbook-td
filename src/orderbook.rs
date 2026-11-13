// ============================================================================
// HFT IMPLEMENTATION: FLAT ARRAY + 3-LEVEL BITMAPS
// ============================================================================

use crate::interfaces::{OrderBook, Price, Quantity, Side, Update};

// Nous supportons 262,144 niveaux de prix (2^18).
// En production HFT, on applique un "offset" (price - MIN_PRICE) pour faire rentrer
// la plage de prix dans cet espace.
const N_PRICES: usize = 262_144; 
const PRICE_MASK: usize = N_PRICES - 1;

const L0_SIZE: usize = N_PRICES / 64; // 4096
const L0_MASK: usize = L0_SIZE - 1;

const L1_SIZE: usize = L0_SIZE / 64;  // 64
const L1_MASK: usize = L1_SIZE - 1;

pub struct OrderBookImpl {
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

    // Suivi de la quantité totale en O(1)
    total_bids: Quantity,
    total_asks: Quantity,
}

impl OrderBook for OrderBookImpl {
    fn new() -> Self {
        Self {
            bids_qty: vec![0; N_PRICES],
            asks_qty: vec![0; N_PRICES],

            bids_l0: vec![0; L0_SIZE],
            bids_l1: vec![0; L1_SIZE],
            bids_l2: 0,

            asks_l0: vec![0; L0_SIZE],
            asks_l1: vec![0; L1_SIZE],
            asks_l2: 0,

            total_bids: 0,
            total_asks: 0,
        }
    }

    #[inline(always)]
    fn apply_update(&mut self, update: Update) {
        match update {
            Update::Set { price, quantity, side } => {
                // Le mask bit-à-bit force Rust à ignorer les bounds checks
                let p = (price as usize) & PRICE_MASK; 
                if quantity == 0 {
                    self.remove_level(p, side);
                } else {
                    self.insert_level(p, quantity, side);
                }
            }
            Update::Remove { price, side } => {
                self.remove_level((price as usize) & PRICE_MASK, side);
            }
        }
    }

    #[inline(always)]
    fn get_spread(&self) -> Option<Price> {
        // Soustraction en O(1)
        Some(self.get_best_ask()? - self.get_best_bid()?)
    }

    #[inline(always)]
    fn get_best_bid(&self) -> Option<Price> {
        if self.bids_l2 == 0 {
            return None;
        }
        
        // Pour les Bids (achats), on cherche le prix le PLUS HAUT
        // On utilise leading_zeros() (instruction LZCNT)
        let idx2 = 63 - self.bids_l2.leading_zeros() as usize;
        
        let l1_word = self.bids_l1[idx2];
        let idx1 = 63 - l1_word.leading_zeros() as usize;
        
        let l0_word = self.bids_l0[idx2 * 64 + idx1];
        let idx0 = 63 - l0_word.leading_zeros() as usize;

        Some((idx2 * 4096 + idx1 * 64 + idx0) as Price)
    }

    #[inline(always)]
    fn get_best_ask(&self) -> Option<Price> {
        if self.asks_l2 == 0 {
            return None;
        }

        // Pour les Asks (ventes), on cherche le prix le PLUS BAS
        // On utilise trailing_zeros() (instruction TZCNT)
        let idx2 = self.asks_l2.trailing_zeros() as usize;
        
        let l1_word = self.asks_l1[idx2];
        let idx1 = l1_word.trailing_zeros() as usize;
        
        let l0_word = self.asks_l0[idx2 * 64 + idx1];
        let idx0 = l0_word.trailing_zeros() as usize;

        Some((idx2 * 4096 + idx1 * 64 + idx0) as Price)
    }

    #[inline(always)]
    fn get_quantity_at(&self, price: Price, side: Side) -> Option<Quantity> {
        let p = (price as usize) & PRICE_MASK;
        let qty = match side {
            Side::Bid => self.bids_qty[p],
            Side::Ask => self.asks_qty[p],
        };
        
        if qty > 0 { Some(qty) } else { None }
    }

    fn get_top_levels(&self, side: Side, n: usize) -> Vec<(Price, Quantity)> {
        let mut res = Vec::with_capacity(n);
        
        match side {
            Side::Bid => {
                let mut l2 = self.bids_l2;
                while l2 != 0 && res.len() < n {
                    let idx2 = 63 - l2.leading_zeros() as usize;
                    let mut l1 = self.bids_l1[idx2];
                    
                    while l1 != 0 && res.len() < n {
                        let idx1 = 63 - l1.leading_zeros() as usize;
                        let mut l0 = self.bids_l0[idx2 * 64 + idx1];
                        
                        while l0 != 0 && res.len() < n {
                            let idx0 = 63 - l0.leading_zeros() as usize;
                            let p = idx2 * 4096 + idx1 * 64 + idx0;
                            
                            res.push((p as Price, self.bids_qty[p]));
                            l0 &= !(1 << idx0); // Efface le bit pour passer au suivant
                        }
                        l1 &= !(1 << idx1);
                    }
                    l2 &= !(1 << idx2);
                }
            }
            Side::Ask => {
                let mut l2 = self.asks_l2;
                while l2 != 0 && res.len() < n {
                    let idx2 = l2.trailing_zeros() as usize;
                    let mut l1 = self.asks_l1[idx2];
                    
                    while l1 != 0 && res.len() < n {
                        let idx1 = l1.trailing_zeros() as usize;
                        let mut l0 = self.asks_l0[idx2 * 64 + idx1];
                        
                        while l0 != 0 && res.len() < n {
                            let idx0 = l0.trailing_zeros() as usize;
                            let p = idx2 * 4096 + idx1 * 64 + idx0;
                            
                            res.push((p as Price, self.asks_qty[p]));
                            l0 &= !(1 << idx0);
                        }
                        l1 &= !(1 << idx1);
                    }
                    l2 &= !(1 << idx2);
                }
            }
        }
        res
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
    fn insert_level(&mut self, p: usize, qty: Quantity, side: Side) {
        let bit0 = p & 63; // p % 64
        let word0 = (p / 64) & L0_MASK;
        let bit1 = word0 & 63;
        let word1 = (word0 / 64) & L1_MASK;
        let bit2 = word1;

        match side {
            Side::Bid => {
                let old_qty = self.bids_qty[p];
                self.total_bids = self.total_bids + qty - old_qty;
                self.bids_qty[p] = qty;

                self.bids_l0[word0] |= 1 << bit0;
                self.bids_l1[word1] |= 1 << bit1;
                self.bids_l2 |= 1 << bit2;
            }
            Side::Ask => {
                let old_qty = self.asks_qty[p];
                self.total_asks = self.total_asks + qty - old_qty;
                self.asks_qty[p] = qty;

                self.asks_l0[word0] |= 1 << bit0;
                self.asks_l1[word1] |= 1 << bit1;
                self.asks_l2 |= 1 << bit2;
            }
        }
    }

    #[inline(always)]
    fn remove_level(&mut self, p: usize, side: Side) {
        let bit0 = p & 63;
        let word0 = (p / 64) & L0_MASK;
        let bit1 = word0 & 63;
        let word1 = (word0 / 64) & L1_MASK;
        let bit2 = word1;

        match side {
            Side::Bid => {
                let old_qty = self.bids_qty[p];
                if old_qty == 0 { return; } // Déjà vide
                
                self.total_bids -= old_qty;
                self.bids_qty[p] = 0;

                self.bids_l0[word0] &= !(1 << bit0);
                if self.bids_l0[word0] == 0 {
                    self.bids_l1[word1] &= !(1 << bit1);
                    if self.bids_l1[word1] == 0 {
                        self.bids_l2 &= !(1 << bit2);
                    }
                }
            }
            Side::Ask => {
                let old_qty = self.asks_qty[p];
                if old_qty == 0 { return; }
                
                self.total_asks -= old_qty;
                self.asks_qty[p] = 0;

                self.asks_l0[word0] &= !(1 << bit0);
                if self.asks_l0[word0] == 0 {
                    self.asks_l1[word1] &= !(1 << bit1);
                    if self.asks_l1[word1] == 0 {
                        self.asks_l2 &= !(1 << bit2);
                    }
                }
            }
        }
    }
}