//! Independent custody rules from the specification; this module reads no production state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Residence {
    Resident,
    Terminal,
    Absent,
}
pub(super) struct Model {
    pub(super) residence: Residence,
    pub(super) pending: u8,
    pub(super) holder: bool,
    pub(super) states: [u8; 3],
    pub(super) now: u64,
    replay: [bool; 3],
}
impl Model {
    pub(super) fn new(now: u64) -> Self {
        Self {
            residence: Residence::Resident,
            pending: 7,
            holder: false,
            states: [0; 3],
            now,
            replay: [false; 3],
        }
    }
    pub(super) fn ack(&mut self, slot: usize, stored: bool) {
        if self.states[slot] == 1 {
            self.states[slot] = 2;
        }
        if self.residence == Residence::Resident && self.pending & (1 << slot) != 0 {
            self.pending &= !(1 << slot);
            self.holder |= stored;
            if self.pending == 0 {
                self.residence = Residence::Terminal;
            }
        }
    }
    pub(super) fn evict(&mut self) {
        if self.residence == Residence::Resident {
            self.residence = Residence::Terminal;
            self.pending = 0;
        }
    }
    pub(super) fn expire(&mut self) {
        self.residence = Residence::Absent;
        self.pending = 0;
    }
    pub(super) fn dormant(&mut self, slot: usize) {
        self.replay[slot] =
            self.residence == Residence::Resident && self.pending & (1 << slot) != 0;
        self.states[slot] = 1;
        if self.residence == Residence::Resident {
            self.pending &= !(1 << slot);
            if self.pending == 0 {
                self.residence = Residence::Terminal;
            }
        }
    }
    pub(super) fn reactivate(&mut self, slot: usize) {
        if self.states[slot] != 0 && self.replay[slot] && self.residence == Residence::Resident {
            self.pending |= 1 << slot;
        }
        self.states[slot] = 0;
    }
}
