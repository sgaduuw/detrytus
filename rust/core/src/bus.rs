//! Physical memory and devices (docs/isa.md 5.3, docs/platform.md).
//!
//! The sign of a physical page number picks the region: page 0 is the
//! boot page (read-only to the CPU), positive pages up to `ram_pages`
//! are RAM, negative pages are devices. The platform's devices are built
//! in: the console at page −1, power control at page −2, the hart
//! controller at pages −3 and −4, the interrupt controller at page −13,
//! the block device at page −14, the binary floating point
//! coprocessor at page −15 and the network device at page −16.
//!
//! The boot page and RAM are the bus's [`Ram`], a type parameter: rounds
//! mode's [`TryteRam`] by default (ram.rs). It also keeps each hart's
//! `lr` reservation, so that a store by one hart breaks another's.
//! Which hart an access is for comes with it, in the hart's [`Context`].

use std::collections::VecDeque;

use crate::accel::{JitMemory, RamView};
use crate::block::{BLOCK_PAGE, BLOCK_READ, BLOCK_TRYTES, BlockDevice, Request, Transfer};
use crate::clock::Clock;
use crate::fpu::{FPU_PAGE, Fpu};
use crate::harts::{HartController, LOCAL_PAGE, SLOTS_PAGE};
use crate::irq::{BLOCK_SOURCE, CONSOLE_SOURCE, IRQ_PAGE, InterruptController, Lines, NET_SOURCE};
use crate::latency::{DeviceLatency, TimeBase};
use crate::memory::{Context, Memory};
use crate::net::Sending;
use crate::net::{self, Buffer, FRAME_MAX, FRAME_MIN, NET_PAGE, NetDevice, POLL_ROUNDS, Ready};
use crate::packed::PackedRam;
use crate::ram::{Ram, RamId, TryteRam};
use crate::trits::split_high;

pub const PAGE_TRITS: u32 = 9;
pub const PAGE: i64 = 19683;
pub(crate) const HALF_PAGE: i64 = PAGE / 2;

/// Where a device that writes RAM has its RESET register, from its page's
/// centre: the same on each, so a kernel resets any with one store.
pub const DEVICE_RESET: i64 = 21;

pub const CONSOLE_PAGE: i64 = -1;
pub const POWER_PAGE: i64 = -2;
pub const CONSOLE_OUT: i64 = CONSOLE_PAGE * PAGE;
pub const CONSOLE_IN: i64 = CONSOLE_OUT + 3;
/// Read-only: the terminal the console is shown on, in rows and columns
/// of characters, or 0 when that is not known (Console::rows).
pub const CONSOLE_ROWS: i64 = CONSOLE_OUT + 6;
pub const CONSOLE_COLUMNS: i64 = CONSOLE_OUT + 9;
pub const POWER_OFF: i64 = POWER_PAGE * PAGE;
/// Read-only: how many RAM pages the machine has, so a kernel need not
/// be built for one size of machine.
pub const RAM_SIZE: i64 = POWER_OFF + 3;
/// Read-only: the real-time clock, whole seconds since the Unix epoch
/// (clock.rs). Reading it latches CLOCK_MICROS for the reading hart.
pub const CLOCK: i64 = POWER_OFF + 6;
/// Read-only: the microseconds past the second the hart's last read of
/// CLOCK gave, 0 to 999,999.
pub const CLOCK_MICROS: i64 = POWER_OFF + 9;
/// Read-only: the monotonic clock, whole seconds since the machine
/// started (clock.rs). Reading it latches MONO_NANOS for the reading hart.
pub const MONO: i64 = POWER_OFF + 12;
/// Read-only: the nanoseconds past the second the hart's last read of
/// MONO gave, 0 to 999,999,999.
pub const MONO_NANOS: i64 = POWER_OFF + 15;

/// The most RAM a machine can have: every positive page number an
/// 18-trit physical page number holds, (3^18 − 1) / 2.
pub const MAX_RAM_PAGES: i64 = 193_710_244;

/// What console in reads when there is no character: nothing yet, or
/// nothing ever again. Any negative read is "no character".
pub const CONSOLE_EMPTY: i64 = -1;
pub const CONSOLE_CLOSED: i64 = -2;

/// What a physical access is for: devices hold neither code nor page
/// tables, and only stores are refused by the boot page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Fetch,
    Load,
    Store,
    Walk,
}

/// Why a physical access did not complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusError {
    /// Nothing behind the address, or an access it refuses.
    Fault(i64),
    /// The program wrote its exit code to the power-off device.
    Halt(i64),
}

/// Characters out, characters in: one code point per access. Once
/// closed, a read past the end of the input says no more will come.
#[derive(Default)]
pub struct Console {
    pub output: Vec<u32>,
    pub input: VecDeque<i64>,
    pub closed: bool,
    /// The size of the terminal showing the output, as a virtual
    /// console's: 0 by 0 when unknown (no terminal, nothing given). The
    /// host keeps it current; software reads it when it lays out a screen.
    pub rows: i64,
    pub columns: i64,
}

impl Console {
    pub fn feed(&mut self, text: &str) {
        self.input.extend(text.chars().map(|c| c as i64));
    }

    /// Take the next code point, or say why there is none.
    pub fn read(&mut self) -> i64 {
        match self.input.pop_front() {
            Some(c) => c,
            None if self.closed => CONSOLE_CLOSED,
            None => CONSOLE_EMPTY,
        }
    }

    /// Interrupt source 1: a read would not return CONSOLE_EMPTY.
    pub fn wants_attention(&self) -> bool {
        self.closed || !self.input.is_empty()
    }

    /// The output as text; code points that are not characters (lone
    /// surrogates) become U+FFFD.
    pub fn text(&self) -> String {
        self.output.iter().map(|&c| char::from_u32(c).unwrap_or('\u{FFFD}')).collect()
    }

    /// The output as text, emptied: what was printed since the last call.
    /// Each code point is its own character, so no call splits one.
    pub fn take_text(&mut self) -> String {
        self.output.drain(..).map(|c| char::from_u32(c).unwrap_or('\u{FFFD}')).collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Region {
    Boot,
    Ram,
    Console,
    Power,
    Harts,
    Irq,
    Block,
    Fpu,
    Net,
}

impl Region {
    /// Whether an access here may change what the machine looks at
    /// between steps: interrupt lines, harts started or stopped,
    /// transfers begun. Memory may not, nor may the floating point
    /// coprocessor, which only computes for the hart using it.
    fn is_machine_device(self) -> bool {
        !matches!(self, Region::Boot | Region::Ram | Region::Fpu)
    }
}

// Inline: the JIT crate and the bus's generic code, compiled outside
// the core, call it on every access.
#[inline]
pub fn page_of(addr: i64) -> i64 {
    split_high(addr, PAGE_TRITS)
}

/// Tryte-addressed physical memory: the memory map, the devices, and
/// the boot page and RAM as `R` lays them out.
pub struct Bus<R: Ram = TryteRam> {
    pub ram_pages: i64,
    ram: R,
    pub console: Console,
    pub harts: HartController,
    pub irq: InterruptController,
    pub block: BlockDevice,
    pub fpu: Fpu,
    pub net: NetDevice,
    /// The real-time clock, in the power page.
    pub clock: Clock,
    /// The machine's clock, for devices that take time: set by the
    /// machine before each step, and the same for every hart in a
    /// round, so it is the devices' clock rather than a hart's. Rounds,
    /// or host microseconds in parallel mode (`time_base`).
    pub now: i64,
    /// What the devices that take time cost.
    pub latency: DeviceLatency,
    /// What `now` counts, rounds or host microseconds, and so whose
    /// figures `latency` means: rounds unless the machine says otherwise.
    pub time_base: TimeBase,
    /// Whether a hart keeps the code it decoded until its own `fence.i`,
    /// whoever wrote over it (`run --strict-fence-i`). Off, a store over
    /// decoded code is seen by the next fetch.
    pub strict_fence_i: bool,
}

/// The round before a device's command finishes at `done_at`, if one is
/// in flight, and no earlier than `now`: when an idle machine must look
/// again.
fn wake_before(done_at: Option<i64>, now: i64) -> Option<i64> {
    done_at.map(|t| (t - 1).max(now))
}

impl Bus {
    /// A bus with one hart, hart 0.
    pub fn new(ram_pages: i64) -> Self {
        Self::with_harts(ram_pages, &[0])
    }

    /// A bus whose hart controller has the harts in `present`.
    pub fn with_harts(ram_pages: i64, present: &[i64]) -> Self {
        Self::with_ram(ram_pages, present, TryteRam::default())
    }

    /// Reserve the word at a physical address for hart h.
    pub fn reserve(&mut self, h: i64, addr: i64) {
        self.ram.reserve(h, addr);
    }

    /// Every non-zero tryte of memory, in address order.
    pub fn trytes(&self) -> Vec<(i64, i64)> {
        self.ram.trytes()
    }
}

/// Rounds mode's bus on its own RAM: compiled code's pages are
/// `TryteRam`'s, `i16` trytes (`TryteRam::page_ptr`).
// SAFETY: `ram_page` gives the centre `i16` of a whole TryteRam page
// (`page_ptr`), the form TryteRam's lowering reads; pages are never freed
// while the RAM lives and never borrowed `&mut` (#173, `Page`), so no
// access invalidates it; the id is `RamId::fresh`'s, by `Default`, and
// TryteRam is not `Clone`, so no other RAM has it.
unsafe impl JitMemory for Bus {
    type Layout = TryteRam;
    const HOST_CLOCK: bool = false;
    const STALE_CODE: bool = false;

    #[inline]
    fn ram_id(&self) -> RamId {
        self.ram.id()
    }

    /// A pointer to the tryte at the page's centre, so tryte `addr` is
    /// at `addr - page * PAGE` from it. The page is allocated if it was
    /// not yet; pages are never freed, so the pointer stays valid as long
    /// as the RAM.
    fn ram_page(&mut self, page: i64, store_by: Option<i64>) -> Option<*mut u8> {
        if !(1..=self.ram_pages).contains(&page) {
            return None;
        }
        self.ram.page_ptr(page, store_by).map(<*mut i16>::cast)
    }

    #[inline]
    fn ram_view(&self, h: i64) -> RamView {
        RamView { code_pages: self.ram.code_pages(), reserved: self.ram.reserved_by_others(h) }
    }

    fn code_writes_on(&self, page: i64) -> u64 {
        Bus::code_writes_on(self, page)
    }

    fn code_writes_settled_on(&self, page: i64) -> u64 {
        Bus::code_writes_settled_on(self, page)
    }

    /// Never called: no page takes stores in place while another hart
    /// holds a reservation (`page_ptr`).
    fn cleared(&mut self) {}
}

/// Rounds mode's bus on parallel mode's layout (`run --ram packed`):
/// compiled code's pages are `PackedRam`'s, a host word to a word, and
/// it checks epochs and code marks itself on each store, so every RAM
/// page takes stores directly and the RAM adds nothing to the view.
// SAFETY: `ram_page` gives a `PackedRam` page's first word
// (`PackedRam::jit_page`), the form PackedRam's lowering reads; pages
// are freed only with the RAM, and Rust reaches them only through
// `&self`, to atomics, so no access invalidates the pointer. The bus
// owns its RAM and one thread runs it, so compiled code's accesses never
// overlap the RAM's own: the contract's clause for a RAM threads share
// does not arise here, and belongs on parallel mode's `Port` (#114,
// stage 5, PR 4). The id is the RAM's own, made fresh in
// `PackedRam::new`, and PackedRam is not `Clone`.
unsafe impl JitMemory for Bus<PackedRam> {
    type Layout = PackedRam;
    const HOST_CLOCK: bool = false;
    const STALE_CODE: bool = false;

    #[inline]
    fn ram_id(&self) -> RamId {
        self.ram.jit_id()
    }

    /// The page's first word, so word `w` of the page is `8 w` bytes
    /// from it (`packed::jit`). The page is allocated if it was not yet.
    /// A store needs nothing of the page beyond that: compiled code
    /// leaves a store over an epoch or a decoded word to the core.
    fn ram_page(&mut self, page: i64, _store_by: Option<i64>) -> Option<*mut u8> {
        (1..=self.ram_pages).contains(&page).then(|| self.ram.jit_page(page))
    }

    #[inline]
    fn ram_view(&self, _: i64) -> RamView {
        RamView::NONE
    }

    fn code_writes_on(&self, page: i64) -> u64 {
        Bus::code_writes_on(self, page)
    }

    fn code_writes_settled_on(&self, page: i64) -> u64 {
        Bus::code_writes_settled_on(self, page)
    }

    /// Nothing more: one thread runs the harts, and the machine ends
    /// the batch of rounds on the hart's count of breaks.
    fn cleared(&mut self) {}
}

impl<R: Ram> Bus<R> {
    /// A bus whose hart controller has the harts in `present`, on `ram`,
    /// which holds the boot page and `ram_pages` pages of RAM. The RAM
    /// comes built, and by value, so that it can be a handle to a RAM
    /// that others hold too (parallel mode's harts); how a layout is
    /// built is its own constructor's business.
    ///
    /// A RAM built for another count of pages is refused (a panic): the
    /// bus would hand it pages it does not have.
    pub fn with_ram(ram_pages: i64, present: &[i64], ram: R) -> Self {
        if let Some(pages) = ram.ram_pages() {
            assert_eq!(pages, ram_pages, "a RAM of {pages} pages for a bus of {ram_pages}");
        }
        Bus {
            ram_pages,
            ram,
            console: Console::default(),
            harts: HartController::new(present),
            irq: InterruptController::default(),
            block: BlockDevice::default(),
            fpu: Fpu::default(),
            net: NetDevice::default(),
            clock: Clock::default(),
            now: 0,
            latency: DeviceLatency::default(),
            time_base: TimeBase::default(),
            strict_fence_i: false,
        }
    }

    /// How many code writes have hit physical page `page`
    /// (`Ram::code_writes_on`): none on a page outside the boot page and
    /// RAM, which holds no decoded code.
    pub fn code_writes_on(&self, page: i64) -> u64 {
        if (0..=self.ram_pages).contains(&page) { self.ram.code_writes_on(page) } else { 0 }
    }

    /// How many of those have been counted on the RAM too
    /// (`Ram::code_writes_settled_on`), with the same pages counted.
    pub fn code_writes_settled_on(&self, page: i64) -> u64 {
        if (0..=self.ram_pages).contains(&page) { self.ram.code_writes_settled_on(page) } else { 0 }
    }

    /// The devices' interrupt lines, by source.
    fn lines(&self) -> Lines {
        let mut lines = Lines::default();
        lines[CONSOLE_SOURCE as usize] = self.console.wants_attention();
        lines[BLOCK_SOURCE as usize] = self.block.finished;
        lines[NET_SOURCE as usize] = self.net.wants_attention();
        lines
    }

    /// Whether hart `h`'s external interrupt is pending: a device source
    /// it can claim, or hot-plug events for it.
    pub fn external_pending(&self, h: i64) -> bool {
        self.harts.event_pending(h) || self.irq.pending_for(h, &self.lines())
    }

    /// Take a block command: read its list of pages, check it, and start
    /// it, or fail it at once.
    fn start_transfer(&mut self, command: i64, first: i64, count: i64, list: i64) {
        let pages =
            if self.block.in_range(first, count) { self.page_list(list, count) } else { None };
        match pages {
            Some(pages) => self.block.begin(Transfer {
                command,
                first,
                pages,
                done_at: self.now + self.latency.block(self.time_base, count),
            }),
            None => self.block.fail(),
        }
    }

    /// The `count` words at physical address `list`, if it is aligned and
    /// each word is on the boot page or in RAM and names a RAM page. A
    /// word anywhere else, on a device page or with nothing behind it,
    /// fails the command, as it names no RAM page.
    fn page_list(&self, list: i64, count: i64) -> Option<Vec<i64>> {
        if list.rem_euclid(3) != 0 {
            return None;
        }
        (0..count)
            .map(|i| {
                let at = list + 3 * i;
                self.backed(at)
                    .then(|| self.ram.word(at))
                    .filter(|p| (1..=self.ram_pages).contains(p))
            })
            .collect()
    }

    /// Whether `addr` is on the boot page or in RAM: the only addresses
    /// the bus hands its `Ram` (ram.rs).
    fn backed(&self, addr: i64) -> bool {
        (0..=self.ram_pages).contains(&page_of(addr))
    }

    /// Whether `len` trytes from `addr` are all RAM. RAM is one run of
    /// pages, so the two ends tell.
    fn in_ram(&self, addr: i64, len: i64) -> bool {
        let ram = 1..=self.ram_pages;
        len >= 1 && ram.contains(&page_of(addr)) && ram.contains(&page_of(addr + len - 1))
    }

    /// Take a send: read the frame, one octet per tryte, and start it, or
    /// fail it at once.
    fn start_send(&mut self, addr: i64, len: i64) {
        let fits = (FRAME_MIN as i64..=FRAME_MAX as i64).contains(&len);
        let frame = if self.net.link.is_some() && fits && self.in_ram(addr, len) {
            (0..len).map(|i| u8::try_from(self.ram.get(addr + i)).ok()).collect()
        } else {
            None
        };
        match frame {
            Some(frame) => self.net.begin_send(Sending {
                frame,
                done_at: self.now + self.latency.send(self.time_base, len),
            }),
            None => self.net.fail_send(),
        }
    }

    fn start_receive(&mut self, buffer: Buffer) {
        if self.in_ram(buffer.addr, buffer.size) {
            self.net.arm(buffer);
        } else {
            self.net.fail_receive();
        }
    }

    /// Ask the link to announce its frames (`Link::wake_with`), for a
    /// caller that waits for them in real time (a live console, which
    /// calls `look_at_link` when `ready` is called): true if it will.
    pub fn listen(&mut self, ready: Ready) -> bool {
        let announces = self.net.link.as_mut().is_some_and(|link| link.wake_with(ready));
        self.net.announces = announces;
        // A frame that waited before the link was asked brings no call.
        self.net.look |= announces;
        announces
    }

    /// Look at the link in the next round, whether or not its number is
    /// a multiple of `POLL_ROUNDS`: the link announced a frame.
    pub fn look_at_link(&mut self) {
        self.net.look = true;
    }

    /// When the network device next needs a round for the link, for a
    /// machine whose harts all wait: now if a frame is ready for the
    /// armed buffer or the link is to be looked at (`look_at_link`), else
    /// the round before the link is next looked at if a frame could come,
    /// unless it announces its frames (`listen`), which plans no look. The
    /// outside world brings those frames, so a paced machine waits for
    /// them in real time.
    pub fn net_wake(&self, now: i64) -> Option<i64> {
        if self.net.armed.is_some() && !self.net.arrived.is_empty() {
            return Some(now);
        }
        if self.net.look {
            return Some(now);
        }
        if self.net.announces {
            return None;
        }
        self.net.link.as_ref().filter(|l| l.may_receive()).map(|_| {
            let next = now + 1;
            next + (POLL_ROUNDS - next.rem_euclid(POLL_ROUNDS)) % POLL_ROUNDS - 1
        })
    }

    /// The round before the block command in flight finishes, if one is,
    /// and no earlier than `now`: the device's own work, as a send's.
    pub fn block_wake(&self, now: i64) -> Option<i64> {
        wake_before(self.block.done_at(), now)
    }

    /// The round before the send in flight finishes, if one is: the
    /// device's own work, which a paced machine need not wait for.
    pub fn send_wake(&self, now: i64) -> Option<i64> {
        wake_before(self.net.done_at(), now)
    }

    /// Move frames: finish the send in flight onto the link, take what
    /// has arrived from the link if `poll`, and fill the armed buffer.
    fn advance_net(&mut self, poll: bool) {
        if let Some(frame) = self.net.end_send(self.now)
            && let Some(link) = &mut self.net.link
        {
            link.send(&frame);
        }
        if poll && let Some(link) = &mut self.net.link {
            let mut frames = Vec::new();
            while let Some(frame) = link.receive() {
                frames.push(frame);
            }
            for frame in frames {
                self.net.arrive(frame);
            }
        }
        if let Some((buffer, frame)) = self.net.next_delivery() {
            self.ram.dma_in(buffer.addr, frame.iter().map(|&octet| octet as i64));
        }
    }

    /// The first round after `now` in which `advance` may do anything:
    /// a block command or send finishing, the link being looked at (on
    /// its schedule if a frame could come, or when told), or a frame ready
    /// for the armed buffer. Until then a round's `advance` changes
    /// nothing.
    pub(crate) fn next_event(&self, now: i64) -> i64 {
        // A due look cannot be seen here today: it is set between chunks
        // and taken by the round every chunk starts with, before
        // `fast_rounds` asks. Kept so that this says what it does.
        if self.net.look || self.net.armed.is_some() && !self.net.arrived.is_empty() {
            return now + 1;
        }
        let poll = self.net.link.as_ref().filter(|l| l.may_receive()).map(|_| {
            let next = now + 1;
            next + (POLL_ROUNDS - next.rem_euclid(POLL_ROUNDS)) % POLL_ROUNDS
        });
        let block = self.block.done_at().map(|t| t.max(now + 1));
        let send = self.net.done_at().map(|t| t.max(now + 1));
        poll.into_iter().chain(block).chain(send).min().unwrap_or(i64::MAX)
    }

    /// Let the devices that take time move on to `now`, looking at the
    /// link once every `POLL_ROUNDS` rounds; and, for a link that
    /// announces its frames (`listen`), when told (`look_at_link`) and as
    /// a send finishes, for a frame it made as it took that one, which it
    /// need not announce (`Link::wake_with`).
    pub fn advance(&mut self) {
        let sent = self.net.announces && self.net.done_at().is_some_and(|t| t <= self.now);
        let told = std::mem::take(&mut self.net.look);
        self.advance_devices(self.now.rem_euclid(POLL_ROUNDS) == 0 || told || sent);
    }

    /// Let the devices that take time move on to `now`, taking frames
    /// from the link if `poll`: rounds mode polls by the round number
    /// (`advance`); parallel mode, whose `now` is host time, on a
    /// schedule of its own (#114).
    /// For detrytus-parallel too, not a stable interface.
    #[doc(hidden)]
    pub fn advance_devices(&mut self, poll: bool) {
        self.advance_block();
        self.advance_net(poll);
    }

    /// Finish the block command in flight if its time has come: copy its
    /// blocks into its pages, or its pages to its blocks.
    fn advance_block(&mut self) {
        if !self.block.done_at().is_some_and(|t| t <= self.now) {
            return;
        }
        let t = self.block.transfer.take().unwrap();
        let disk = self.block.disk.as_mut().expect("a transfer needs a disk");
        let count = t.pages.len() as i64;
        if t.command == BLOCK_READ {
            let data = disk.read(t.first, count);
            for (&page, block) in t.pages.iter().zip(data.chunks(BLOCK_TRYTES)) {
                self.ram.dma_page_in(page, block);
            }
        } else {
            let mut data = Vec::with_capacity(t.pages.len() * BLOCK_TRYTES);
            for &page in &t.pages {
                self.ram.dma_page_out(page, &mut data);
            }
            disk.write(t.first, &data);
        }
        self.block.end();
    }

    fn region(&self, addr: i64, access: Access) -> Result<Region, BusError> {
        let page = page_of(addr);
        let device = matches!(access, Access::Fetch | Access::Walk);
        match page {
            0 if access == Access::Store => Err(BusError::Fault(addr)),
            0 => Ok(Region::Boot),
            p if p > 0 && p <= self.ram_pages => Ok(Region::Ram),
            CONSOLE_PAGE if !device => Ok(Region::Console),
            POWER_PAGE if !device => Ok(Region::Power),
            SLOTS_PAGE | LOCAL_PAGE if !device => Ok(Region::Harts),
            IRQ_PAGE if !device => Ok(Region::Irq),
            BLOCK_PAGE if !device => Ok(Region::Block),
            FPU_PAGE if !device => Ok(Region::Fpu),
            NET_PAGE if !device => Ok(Region::Net),
            _ => Err(BusError::Fault(addr)),
        }
    }

    /// The check for `lr`, `sc` and the AMOs (isa.md 7.9): their word
    /// must be RAM. A device page or the boot page is an access fault,
    /// raised before anything is read or written, so a device sees
    /// nothing. The one place the rule lives; `store_conditional` faults
    /// on it only when the reservation held.
    fn atomic_word(&self, addr: i64) -> Result<(), BusError> {
        if self.is_ram(addr) { Ok(()) } else { Err(BusError::Fault(addr)) }
    }

    /// Memory for a debugger: None for devices, whose reads can have side
    /// effects, and for addresses with nothing behind them.
    pub fn peek(&mut self, addr: i64, width: u32) -> Option<i64> {
        self.walk_read(addr, width).ok()
    }

    /// Write a tryte without access checks: for loaders, not the CPU. A
    /// tryte off the boot page and RAM has nothing to hold it, and is
    /// dropped: no read could see it (`peek` and every access check the
    /// region first).
    pub fn poke(&mut self, addr: i64, tryte: i64) {
        if self.backed(addr) {
            self.ram.poke(addr, tryte);
        }
    }
}

impl<R: Ram> Memory for Bus<R> {
    fn read(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        width: u32,
        access: Access,
    ) -> Result<i64, BusError> {
        let region = self.region(addr, access)?;
        ctx.touched_device |= region.is_machine_device();
        let h = ctx.hart;
        match region {
            Region::Console if addr == CONSOLE_IN => Ok(self.console.read()),
            Region::Console if addr == CONSOLE_ROWS => Ok(self.console.rows),
            Region::Console if addr == CONSOLE_COLUMNS => Ok(self.console.columns),
            Region::Harts => Ok(self.harts.read(addr, h)),
            Region::Irq => {
                let lines = self.lines();
                Ok(self.irq.read(addr, h, &lines))
            }
            Region::Block => Ok(self.block.read(addr)),
            Region::Fpu => Ok(self.fpu.read(addr, h)),
            Region::Net => Ok(self.net.read(addr)),
            Region::Power if addr == RAM_SIZE => Ok(self.ram_pages),
            Region::Power if addr == CLOCK => Ok(self.clock.seconds(h, self.now)),
            Region::Power if addr == CLOCK_MICROS => Ok(self.clock.micros_latched(h)),
            Region::Power if addr == MONO => Ok(self.clock.mono_seconds(h, self.now)),
            Region::Power if addr == MONO_NANOS => Ok(self.clock.nanos_latched(h)),
            Region::Console | Region::Power => Ok(0),
            Region::Boot | Region::Ram if width == 1 => Ok(self.ram.get(addr)),
            Region::Boot | Region::Ram => Ok(self.ram.word(addr)),
        }
    }

    fn write(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        width: u32,
        value: i64,
    ) -> Result<(), BusError> {
        let region = self.region(addr, Access::Store)?;
        ctx.touched_device |= region.is_machine_device();
        match region {
            Region::Console => {
                if addr == CONSOLE_OUT && (0..=0x10FFFF).contains(&value) {
                    self.console.output.push(value as u32);
                }
            }
            Region::Power if addr == POWER_OFF => return Err(BusError::Halt(value)),
            Region::Harts => self.harts.write(addr, ctx.hart, value),
            Region::Irq => self.irq.write(addr, value),
            Region::Block => {
                if let Request::Start { command, first, count, list } =
                    self.block.write(addr, value)
                {
                    self.start_transfer(command, first, count, list);
                }
            }
            Region::Fpu => self.fpu.write(addr, ctx.hart, value),
            Region::Net => match self.net.write(addr, value) {
                net::Request::Send { addr, len } => self.start_send(addr, len),
                net::Request::Receive(buffer) => self.start_receive(buffer),
                net::Request::Nothing => {}
            },
            Region::Power | Region::Boot => {}
            Region::Ram => self.ram.store(ctx, addr, width, value),
        }
        Ok(())
    }

    fn walk_read(&self, addr: i64, width: u32) -> Result<i64, BusError> {
        match self.region(addr, Access::Walk)? {
            Region::Boot | Region::Ram if width == 1 => Ok(self.ram.get(addr)),
            Region::Boot | Region::Ram => Ok(self.ram.word(addr)),
            // `region` gives a walk no device page.
            _ => Err(BusError::Fault(addr)),
        }
    }

    fn update(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        f: impl Fn(i64) -> i64,
    ) -> Result<i64, BusError> {
        self.atomic_word(addr)?;
        Ok(self.ram.update(ctx, addr, f))
    }

    #[inline]
    fn check(&self, addr: i64, access: Access) -> Result<(), BusError> {
        self.region(addr, access).map(|_| ())
    }

    #[inline]
    fn is_ram(&self, addr: i64) -> bool {
        (1..=self.ram_pages).contains(&page_of(addr))
    }

    #[inline]
    fn is_memory(&self, addr: i64, store: bool) -> bool {
        let page = page_of(addr);
        (if store { 1 } else { 0 }..=self.ram_pages).contains(&page) || page == FPU_PAGE
    }

    // A run's bounds within its page are the RAM's to keep; whether its
    // page is RAM is the bus's.

    fn copy_trytes(&mut self, ctx: &mut Context, from: i64, to: i64, k: i64, down: bool) -> bool {
        self.is_ram(from) && self.is_ram(to) && self.ram.copy_trytes(ctx, from, to, k, down)
    }

    fn fill_trytes(&mut self, ctx: &mut Context, to: i64, k: i64, tryte: i64) -> bool {
        self.is_ram(to) && self.ram.fill_trytes(ctx, to, k, tryte)
    }

    fn read_trytes<const N: usize>(
        &mut self,
        first: i64,
        chunks: i64,
        each: impl FnMut(&[i16; N]),
    ) -> bool {
        self.is_ram(first) && self.ram.read_trytes(first, chunks, each)
    }

    fn load_reserved(&mut self, ctx: &mut Context, addr: i64) -> Result<i64, BusError> {
        self.atomic_word(addr)?;
        Ok(self.ram.load_reserved(ctx, addr))
    }

    fn store_conditional(
        &mut self,
        ctx: &mut Context,
        addr: i64,
        value: i64,
    ) -> Result<bool, BusError> {
        match self.atomic_word(addr) {
            Ok(()) => Ok(self.ram.store_conditional(ctx, addr, value)),
            // Not RAM: an `sc` whose reservation holds faults, and one
            // that fails never does. Either way it is used up.
            Err(fault) => {
                if self.ram.take_reservation(ctx) {
                    Err(fault)
                } else {
                    Ok(false)
                }
            }
        }
    }

    #[inline]
    fn holds_reservation(&self, ctx: &Context) -> bool {
        self.ram.holds_reservation(ctx)
    }

    #[inline]
    fn take_reservation(&mut self, ctx: &mut Context) -> bool {
        self.ram.take_reservation(ctx)
    }

    fn mark_code(&mut self, addr: i64) {
        self.ram.mark_code(addr);
    }

    #[inline]
    fn code_writes(&self) -> u64 {
        self.ram.code_writes()
    }

    #[inline]
    fn fence(&mut self, _pred: i64, _succ: i64) {}

    /// False unless strict (`strict_fence_i`): a store over decoded code
    /// is seen at once, so nothing is stale; under strict the hart has
    /// kept what it decoded, and its `fence.i` is when it drops it.
    #[inline]
    fn fence_i(&mut self) -> bool {
        self.strict_fence_i
    }

    #[inline]
    fn strict_fence_i(&self) -> bool {
        self.strict_fence_i
    }

    #[inline]
    fn time(&self, cached: i64) -> i64 {
        cached
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_loopback_link_does_not_cap_the_next_event() {
        use crate::net::{Link, Loopback};
        let mut bus = Bus::new(1);
        bus.net.link = Some(Box::new(Loopback::default()));
        // Nothing can arrive on an empty loopback: no round to look at it.
        assert_eq!(bus.next_event(5), i64::MAX);
        assert_eq!(bus.net_wake(5), None);
        // With a frame queued it is looked at at the next poll round.
        let mut link = Loopback::default();
        link.send(&[1, 2, 3]);
        bus.net.link = Some(Box::new(link));
        assert_eq!(bus.next_event(5), crate::net::POLL_ROUNDS);
        // A link that may always bring a frame keeps its poll round.
        struct Open;
        impl Link for Open {
            fn send(&mut self, _: &[u8]) {}
            fn receive(&mut self) -> Option<Vec<u8>> {
                None
            }
            fn may_receive(&self) -> bool {
                true
            }
        }
        bus.net.link = Some(Box::new(Open));
        assert_eq!(bus.next_event(5), crate::net::POLL_ROUNDS);
    }

    /// A link that announces its frames plans no wake for its next look
    /// while every hart waits: it says when a frame comes, and the next
    /// round then looks (`look_at_link`), on the grid or off it. Running,
    /// the scheduled look stays.
    #[test]
    fn an_announcing_link_plans_no_look_until_told() {
        use crate::net::Link;
        struct Open;
        impl Link for Open {
            fn send(&mut self, _: &[u8]) {}
            fn receive(&mut self) -> Option<Vec<u8>> {
                None
            }
            fn may_receive(&self) -> bool {
                true
            }
            fn wake_with(&mut self, _: Ready) -> bool {
                true
            }
        }
        let mut bus = Bus::new(1);
        bus.net.link = Some(Box::new(Open));
        assert_eq!(bus.net_wake(5), Some(POLL_ROUNDS - 1), "not asked: the scheduled look");
        assert!(bus.listen(std::sync::Arc::new(|| {})));
        bus.now = 1;
        bus.advance(); // the look at the start
        assert_eq!(bus.net_wake(5), None);
        assert_eq!(bus.next_event(5), POLL_ROUNDS, "running, the scheduled look stays");
        bus.look_at_link();
        assert_eq!(bus.net_wake(5), Some(5), "told: the next round looks");
        assert_eq!(bus.next_event(5), 6);
        bus.now = 6;
        bus.advance();
        assert_eq!(bus.net_wake(6), None, "the look is taken once");
    }

    /// Rounds mode looks at the link in rounds that are a multiple of
    /// `POLL_ROUNDS`; under that, whether to look is the caller's, so
    /// parallel mode can poll on host time.
    #[test]
    fn the_link_is_polled_on_poll_rounds_or_when_the_caller_says() {
        use crate::net::{Link, Loopback};
        let mut bus = Bus::new(1);
        let mut link = Loopback::default();
        for _ in 0..4 {
            link.send(&[7; FRAME_MIN]);
        }
        bus.net.link = Some(Box::new(link));
        let arrived = |bus: &Bus| bus.net.arrived.len();
        bus.now = POLL_ROUNDS + 1;
        bus.advance();
        assert_eq!(arrived(&bus), 0, "not a poll round");
        bus.advance_devices(false);
        assert_eq!(arrived(&bus), 0, "not asked to poll");
        bus.advance_devices(true);
        assert_eq!(arrived(&bus), 4, "asked to poll, in any round");
        let mut link = Loopback::default();
        link.send(&[7; FRAME_MIN]);
        bus.net.link = Some(Box::new(link));
        bus.now = 2 * POLL_ROUNDS;
        bus.advance();
        assert_eq!(arrived(&bus), 5, "a poll round");
    }

    /// Parallel mode will move the devices to a thread of their own
    /// (platform.md, Rounds and parallel mode): a disk or link that
    /// could not go there fails to build here.
    #[test]
    fn the_devices_can_move_to_another_thread() {
        fn can_move<T: Send>() {}
        can_move::<Console>();
        can_move::<HartController>();
        can_move::<InterruptController>();
        can_move::<BlockDevice>();
        can_move::<Fpu>();
        can_move::<NetDevice>();
        can_move::<Clock>();
        can_move::<Bus>();
    }

    #[test]
    fn words_are_centred_low_tryte_first() {
        let mut bus = Bus::new(10);
        let ctx = &mut Context::new(0);
        let value = 3 + (-7) * PAGE + 5 * PAGE * PAGE;
        bus.write(ctx, PAGE, 3, value).unwrap();
        let trytes: Vec<i64> =
            (PAGE - 1..=PAGE + 1).map(|a| bus.read(ctx, a, 1, Access::Load).unwrap()).collect();
        assert_eq!(trytes, vec![3, -7, 5]);
        assert_eq!(bus.read(ctx, PAGE, 3, Access::Load), Ok(value));
    }

    #[test]
    fn regions_follow_the_page_sign() {
        let mut bus = Bus::new(10);
        let ctx = &mut Context::new(0);
        assert_eq!(bus.write(ctx, 0, 3, 1), Err(BusError::Fault(0)));
        assert_eq!(bus.read(ctx, 0, 3, Access::Load), Ok(0));
        assert_eq!(bus.read(ctx, 11 * PAGE, 3, Access::Load), Err(BusError::Fault(11 * PAGE)));
        assert_eq!(bus.read(ctx, CONSOLE_OUT, 3, Access::Fetch), Err(BusError::Fault(CONSOLE_OUT)));
        assert_eq!(bus.read(ctx, -5 * PAGE, 3, Access::Load), Err(BusError::Fault(-5 * PAGE)));
        assert_eq!(bus.read(ctx, -3 * PAGE, 3, Access::Fetch), Err(BusError::Fault(-3 * PAGE)));
        assert_eq!(bus.write(ctx, POWER_OFF, 3, 7), Err(BusError::Halt(7)));
    }

    #[test]
    fn the_power_page_holds_a_monotonic_clock() {
        let mut bus = Bus::new(1);
        bus.clock.source = crate::clock::Source::Ticks { start: 1_795_000_000 };
        bus.now = 3_000_042;
        let ctx = &mut Context::new(1);
        assert_eq!(bus.read(ctx, MONO, 3, Access::Load), Ok(3));
        bus.now = 3_999_999; // the latch, not the clock, answers
        assert_eq!(bus.read(ctx, MONO_NANOS, 3, Access::Load), Ok(42_000));
        let ctx = &mut Context::new(0);
        assert_eq!(bus.read(ctx, MONO_NANOS, 3, Access::Load), Ok(0));
        assert_eq!(bus.write(ctx, MONO, 3, 5), Ok(()));
    }

    #[test]
    fn the_power_page_holds_a_real_time_clock() {
        let mut bus = Bus::new(1);
        bus.clock.source = crate::clock::Source::Ticks { start: 1_795_000_000 };
        bus.now = 3_000_042;
        let ctx = &mut Context::new(1);
        assert_eq!(bus.read(ctx, CLOCK, 3, Access::Load), Ok(1_795_000_003));
        bus.now = 3_999_999; // the latch, not the clock, answers
        assert_eq!(bus.read(ctx, CLOCK_MICROS, 3, Access::Load), Ok(42));
        let ctx = &mut Context::new(0); // another hart has latched nothing
        assert_eq!(bus.read(ctx, CLOCK_MICROS, 3, Access::Load), Ok(0));
        assert_eq!(bus.write(ctx, CLOCK, 3, 5), Ok(()));
        assert_eq!(bus.read(ctx, CLOCK, 3, Access::Load), Ok(1_795_000_003));
    }

    #[test]
    fn the_power_page_says_how_much_ram_there_is() {
        let mut bus = Bus::new(MAX_RAM_PAGES);
        let ctx = &mut Context::new(0);
        assert_eq!(bus.read(ctx, RAM_SIZE, 3, Access::Load), Ok(MAX_RAM_PAGES));
        assert_eq!(bus.write(ctx, RAM_SIZE, 3, 5), Ok(()));
        assert_eq!(bus.read(ctx, RAM_SIZE, 3, Access::Load), Ok(MAX_RAM_PAGES));
        let top = MAX_RAM_PAGES * PAGE + HALF_PAGE - 1;
        assert_eq!(bus.write(ctx, top, 3, 42), Ok(()));
        assert_eq!(bus.read(ctx, top, 3, Access::Load), Ok(42));
        assert_eq!(bus.read(ctx, top + 2, 1, Access::Load), Err(BusError::Fault(top + 2)));
    }

    #[test]
    fn the_console_reads_and_writes_code_points() {
        let mut bus = Bus::new(1);
        let ctx = &mut Context::new(0);
        bus.console.feed("Z");
        assert_eq!(bus.read(ctx, CONSOLE_IN, 3, Access::Load), Ok(90));
        assert_eq!(bus.read(ctx, CONSOLE_IN, 3, Access::Load), Ok(CONSOLE_EMPTY));
        bus.console.feed("a");
        bus.console.closed = true;
        assert_eq!(bus.read(ctx, CONSOLE_IN, 3, Access::Load), Ok(97), "input before the end");
        assert_eq!(bus.read(ctx, CONSOLE_IN, 3, Access::Load), Ok(CONSOLE_CLOSED));
        assert_eq!(bus.read(ctx, CONSOLE_ROWS, 3, Access::Load), Ok(0), "no size known");
        bus.console.rows = 24;
        bus.console.columns = 80;
        assert_eq!(bus.read(ctx, CONSOLE_ROWS, 3, Access::Load), Ok(24));
        assert_eq!(bus.read(ctx, CONSOLE_COLUMNS, 3, Access::Load), Ok(80));
        bus.write(ctx, CONSOLE_OUT, 3, 'é' as i64).unwrap();
        bus.write(ctx, CONSOLE_OUT, 3, -5).unwrap(); // not a code point: ignored
        assert_eq!(bus.console.text(), "é");
    }

    #[test]
    fn a_block_list_must_be_aligned_words_naming_ram_pages() {
        let mut bus = Bus::new(5);
        let ctx = &mut Context::new(0);
        bus.write(ctx, PAGE, 3, 2).unwrap();
        bus.write(ctx, PAGE + 3, 3, 5).unwrap();
        assert_eq!(bus.page_list(PAGE, 2), Some(vec![2, 5]));
        assert_eq!(bus.page_list(PAGE + 3, 2), None, "the word after it is 0");
        // A misaligned list fails even where its trytes spell a RAM page.
        bus.poke(PAGE + 5, 3);
        bus.poke(PAGE + 6, 0);
        bus.poke(PAGE + 7, 0);
        assert_eq!(bus.ram.word(PAGE + 6), 3);
        assert_eq!(bus.page_list(PAGE + 6, 1), Some(vec![3]));
        bus.poke(PAGE + 1, 4);
        bus.poke(PAGE + 2, 0);
        bus.poke(PAGE + 3, 0);
        assert_eq!(bus.ram.word(PAGE + 2), 4);
        assert_eq!(bus.page_list(PAGE + 2, 1), None);
    }

    #[test]
    fn a_block_read_breaks_reservations_on_its_pages() {
        use crate::block::{MemoryDisk, block_addr};
        let mut bus = Bus::new(5);
        bus.block.disk = Some(Box::new(MemoryDisk::new(2)));
        let ctx = &mut Context::new(0);
        bus.write(ctx, PAGE, 3, 3).unwrap(); // the list: page 3
        bus.reserve(1, 3 * PAGE + 9000);
        bus.reserve(2, 4 * PAGE);
        bus.write(ctx, block_addr(0), 3, PAGE).unwrap(); // LIST
        bus.write(ctx, block_addr(3), 3, BLOCK_READ).unwrap(); // COMMAND
        bus.now = 1100;
        bus.advance();
        assert!(bus.block.finished);
        assert!(!bus.holds_reservation(&Context::new(1)), "its page was overwritten");
        assert!(bus.holds_reservation(&Context::new(2)), "another page");
    }

    /// Stores a one-block read of page 3 at round `now`, as a guest would.
    fn start_read(bus: &mut Bus, now: i64) {
        use crate::block::{MemoryDisk, block_addr};
        let ctx = &mut Context::new(0);
        bus.block.disk = Some(Box::new(MemoryDisk::new(2)));
        bus.write(ctx, PAGE, 3, 3).unwrap(); // the list: page 3
        bus.write(ctx, block_addr(0), 3, PAGE).unwrap(); // LIST
        bus.write(ctx, block_addr(-3), 3, 1).unwrap(); // COUNT
        bus.now = now;
        bus.write(ctx, block_addr(3), 3, BLOCK_READ).unwrap(); // COMMAND
    }

    /// Stores a send of 14 octets at round `now`, as a guest would.
    fn start_frame(bus: &mut Bus, now: i64) {
        use crate::net::{Loopback, net_addr};
        let ctx = &mut Context::new(0);
        bus.net.link = Some(Box::new(Loopback::default()));
        bus.write(ctx, net_addr(-12), 3, PAGE).unwrap(); // TX_ADDR
        bus.write(ctx, net_addr(-9), 3, 14).unwrap(); // TX_LEN
        bus.now = now;
        bus.write(ctx, net_addr(-6), 3, net::NET_SEND).unwrap(); // TX_COMMAND
    }

    /// A block read overwrites whole pages: a page that held a decoded
    /// word is a code write, once, and one that held none is not.
    #[test]
    fn a_block_read_over_decoded_code_is_a_code_write() {
        let mut bus = Bus::new(5);
        bus.mark_code(4 * PAGE); // decoded, but not on the page read
        start_read(&mut bus, 0);
        bus.now = 1100;
        bus.advance();
        assert!(bus.block.finished && bus.block.done_at().is_none(), "the read finished");
        assert_eq!(bus.code_writes(), 0, "nothing decoded on page 3");
        bus.mark_code(3 * PAGE + 9);
        bus.mark_code(3 * PAGE - 9);
        start_read(&mut bus, 1200);
        bus.now = 2400;
        bus.advance();
        assert!(bus.block.done_at().is_none(), "the second read finished");
        assert_eq!(bus.code_writes(), 1, "two decoded words, one code write");
    }

    /// Under strict `fence.i` a block read over decoded code is still a
    /// code write, and the hart keeps the old word until its own
    /// `fence.i`.
    #[test]
    fn a_strict_hart_keeps_decoded_code_across_a_block_read() {
        use crate::block::{Disk, MemoryDisk};
        use crate::hart::Hart;
        use crate::isa;
        let a0 = isa::reg_number("a0").unwrap();
        let addi = |imm| {
            let op = isa::by_name("addi").unwrap();
            isa::encode(op, &[("rd", a0), ("rs1", a0), ("imm", imm)]).unwrap()
        };
        let at = 3 * PAGE + 9;
        let fence_at = 2 * PAGE; // off the page the read overwrites
        // Block 0: a page holding `addi a0, a0, 100` at `at`.
        let mut page = Vec::new();
        let mut scratch = TryteRam::default();
        scratch.store(&mut Context::new(0), at, 3, addi(100));
        scratch.dma_page_out(3, &mut page);
        let mut disk = MemoryDisk::new(2);
        disk.write(0, &page);
        let mut bus = Bus::new(5);
        bus.strict_fence_i = true;
        let ctx = &mut Context::new(0);
        bus.write(ctx, at, 3, addi(1)).unwrap();
        bus.write(ctx, fence_at, 3, isa::encode(isa::by_name("fence.i").unwrap(), &[]).unwrap())
            .unwrap();
        let mut hart = Hart::new(0);
        let mut run = |bus: &mut Bus, pc| {
            hart.pc = pc;
            hart.step(bus).unwrap();
            hart.reg("a0").unwrap()
        };
        assert_eq!(run(&mut bus, at), 1);
        start_read(&mut bus, 0);
        bus.block.disk = Some(Box::new(disk)); // start_read attached a blank one
        bus.now = 1100;
        bus.advance();
        assert!(bus.block.finished && bus.block.done_at().is_none(), "the read finished");
        assert_eq!(bus.code_writes(), 1, "still a code write");
        assert_eq!(run(&mut bus, at), 2, "the old word");
        run(&mut bus, fence_at);
        assert_eq!(run(&mut bus, at), 102, "the new word after fence.i");
    }

    /// A received frame is a device's store: its octets land one a
    /// tryte, it breaks every reservation on a word it touches, and over
    /// a decoded word it is a code write.
    #[test]
    fn a_received_frame_lands_breaks_reservations_and_hits_decoded_code() {
        let mut bus = Bus::new(5);
        let addr = 2 * PAGE; // 14 octets: 2 * PAGE to 2 * PAGE + 13
        bus.reserve(1, addr + 12); // its last whole word: addr + 11 to addr + 13
        bus.reserve(2, addr + 15); // the first word past it
        bus.mark_code(addr + 3);
        bus.net.arm(net::Buffer { addr, size: 14 });
        bus.net.arrive((0..14).map(|i| 200 + i).collect());
        bus.advance();
        let ctx = &mut Context::new(0);
        let got: Vec<i64> =
            (addr..addr + 14).map(|a| bus.read(ctx, a, 1, Access::Load).unwrap()).collect();
        assert_eq!(got, (200..214).collect::<Vec<i64>>(), "the octets, one a tryte");
        assert!(!bus.holds_reservation(&Context::new(1)), "a word the frame touched");
        assert!(bus.holds_reservation(&Context::new(2)), "a word past the frame");
        assert_eq!(bus.code_writes(), 1, "over a decoded word");
    }

    /// A received frame breaks every reservation on a word it touches,
    /// a word it shares only one tryte with at either end included, and
    /// no other; a decoded word it shares one tryte with is a code write.
    #[test]
    fn a_received_frame_breaks_reservations_on_words_it_only_clips() {
        let mut bus = Bus::new(5);
        let c = 2 * PAGE; // a word's centre
        let addr = c + 1; // 14 octets: c + 1 to c + 14
        bus.reserve(1, c - 3); // c - 4 to c - 2: below the frame
        bus.reserve(2, c); // c - 1 to c + 1: its top tryte is the frame's first
        bus.reserve(3, c + 15); // c + 14 to c + 16: its low tryte is the frame's last
        bus.reserve(4, c + 18); // c + 17 to c + 19: above the frame
        bus.mark_code(c + 15);
        bus.net.arm(net::Buffer { addr, size: 14 });
        bus.net.arrive((0..14).map(|i| 200 + i).collect());
        bus.advance();
        let held = |h| bus.holds_reservation(&Context::new(h));
        assert!(held(1), "a word below the frame");
        assert!(!held(2), "a word whose top tryte is the frame's first");
        assert!(!held(3), "a word whose low tryte is the frame's last");
        assert!(held(4), "a word above the frame");
        assert_eq!(bus.code_writes(), 1, "a decoded word the frame clips");
    }

    #[test]
    fn realistic_latency_keeps_the_stated_rounds() {
        use crate::block::{ROUNDS_PER_BLOCK, SETUP_ROUNDS};
        use crate::net::TX_SETUP_ROUNDS;
        let (mut bus, mut send) = (Bus::new(5), Bus::new(5));
        assert_eq!(bus.latency, DeviceLatency::Realistic);
        start_read(&mut bus, 7);
        start_frame(&mut send, 7);
        assert_eq!(bus.block.done_at(), Some(7 + SETUP_ROUNDS + ROUNDS_PER_BLOCK));
        assert_eq!(send.net.done_at(), Some(7 + TX_SETUP_ROUNDS + 14));
    }

    #[test]
    fn no_latency_finishes_a_block_command_and_a_send_in_the_next_round() {
        let (mut bus, mut send) = (Bus::new(5), Bus::new(5));
        bus.latency = DeviceLatency::Dropped;
        send.latency = DeviceLatency::Dropped;
        start_read(&mut bus, 7);
        start_frame(&mut send, 7);
        for b in [&mut bus, &mut send] {
            b.advance();
        }
        assert!(!bus.block.finished && !send.net.tx_finished, "not in the round it was stored");
        assert_eq!(bus.block.done_at(), Some(8));
        assert_eq!(send.net.done_at(), Some(8));
        for b in [&mut bus, &mut send] {
            b.now = 8;
            b.advance();
        }
        assert!(bus.block.finished, "done the next round");
        assert!(send.net.tx_finished, "done the next round");
    }

    #[test]
    fn a_store_breaks_other_harts_reservations_only() {
        let mut bus = Bus::new(10);
        let ctx = &mut Context::new(2);
        bus.reserve(1, PAGE);
        bus.reserve(2, PAGE + 3);
        bus.write(ctx, PAGE + 2, 1, 5).unwrap(); // hart 2's own word: kept
        assert!(bus.take_reservation(&mut Context::new(1)), "hart 2's store missed hart 1's word");
        bus.reserve(1, PAGE);
        bus.write(ctx, PAGE + 1, 1, 5).unwrap();
        assert!(bus.take_reservation(&mut Context::new(2)));
        assert!(!bus.take_reservation(&mut Context::new(1)));
    }

    #[test]
    fn the_broken_count_moves_only_when_another_harts_reservation_goes() {
        let mut bus = Bus::new(10);
        let moved = |bus: &mut Bus, ctx: &mut Context, addr: i64, width: u32| {
            let before = ctx.broken;
            bus.write(ctx, addr, width, 5).unwrap();
            ctx.broken - before
        };
        let (zero, one) = (&mut Context::new(0), &mut Context::new(1));
        assert_eq!(moved(&mut bus, zero, PAGE, 3), 0, "no reservation at all");
        bus.reserve(1, PAGE);
        assert_eq!(moved(&mut bus, one, PAGE, 3), 0, "the hart's own reservation");
        bus.reserve(2, PAGE + 9);
        assert_eq!(moved(&mut bus, zero, PAGE + 2, 1), 0, "a tryte just outside the word");
        assert_eq!(moved(&mut bus, zero, PAGE - 3, 3), 0, "a word just outside it");
        assert_eq!(moved(&mut bus, zero, PAGE + 1, 1), 1, "a tryte of hart 1's word");
        assert!(
            !bus.holds_reservation(&Context::new(1)) && bus.holds_reservation(&Context::new(2))
        );
        assert_eq!(moved(&mut bus, zero, PAGE + 1, 1), 0, "nothing left there to break");
        assert_eq!(moved(&mut bus, zero, PAGE + 11, 3), 1, "a word overlapping hart 2's");
        assert!(!bus.holds_reservation(&Context::new(2)));
    }

    /// A `Ram` that refuses any address the bus promised never to hand
    /// it (ram.rs: "a `Ram` is handed only addresses on the boot page or
    /// in RAM"), so a test on it shows where the bus breaks that promise.
    struct OnlyItsOwn {
        ram: TryteRam,
        pages: i64,
    }

    impl OnlyItsOwn {
        /// A bus of `pages` pages of RAM, on this RAM.
        fn bus(pages: i64) -> Bus<OnlyItsOwn> {
            Bus::with_ram(pages, &[0], OnlyItsOwn { ram: TryteRam::default(), pages })
        }

        fn check(&self, addr: i64) {
            let page = page_of(addr);
            assert!((0..=self.pages).contains(&page), "the bus handed its RAM {addr}, page {page}");
        }
    }

    impl Ram for OnlyItsOwn {
        fn ram_pages(&self) -> Option<i64> {
            Some(self.pages)
        }
        fn get(&self, addr: i64) -> i64 {
            self.check(addr);
            self.ram.get(addr)
        }
        fn word(&self, addr: i64) -> i64 {
            self.check(addr);
            self.ram.word(addr)
        }
        fn store(&mut self, ctx: &mut Context, addr: i64, width: u32, value: i64) {
            self.check(addr);
            self.ram.store(ctx, addr, width, value)
        }
        fn update(&mut self, ctx: &mut Context, addr: i64, f: impl Fn(i64) -> i64) -> i64 {
            self.check(addr);
            self.ram.update(ctx, addr, f)
        }
        fn load_reserved(&mut self, ctx: &mut Context, addr: i64) -> i64 {
            self.check(addr);
            self.ram.load_reserved(ctx, addr)
        }
        fn store_conditional(&mut self, ctx: &mut Context, addr: i64, value: i64) -> bool {
            self.check(addr);
            self.ram.store_conditional(ctx, addr, value)
        }
        fn holds_reservation(&self, ctx: &Context) -> bool {
            self.ram.holds_reservation(ctx)
        }
        fn take_reservation(&mut self, ctx: &mut Context) -> bool {
            self.ram.take_reservation(ctx)
        }
        fn copy_trytes(
            &mut self,
            ctx: &mut Context,
            from: i64,
            to: i64,
            k: i64,
            down: bool,
        ) -> bool {
            self.check(from);
            self.check(to);
            self.ram.copy_trytes(ctx, from, to, k, down)
        }
        fn fill_trytes(&mut self, ctx: &mut Context, to: i64, k: i64, tryte: i64) -> bool {
            self.check(to);
            self.ram.fill_trytes(ctx, to, k, tryte)
        }
        fn read_trytes<const N: usize>(
            &mut self,
            first: i64,
            chunks: i64,
            each: impl FnMut(&[i16; N]),
        ) -> bool {
            self.check(first);
            self.ram.read_trytes(first, chunks, each)
        }
        fn poke(&mut self, addr: i64, tryte: i64) {
            self.check(addr);
            self.ram.poke(addr, tryte)
        }
        fn dma_page_in(&mut self, page: i64, trytes: &[i16]) {
            self.check(page * PAGE);
            self.ram.dma_page_in(page, trytes)
        }
        fn dma_page_out(&self, page: i64, out: &mut Vec<i16>) {
            self.check(page * PAGE);
            self.ram.dma_page_out(page, out)
        }
        fn dma_in(&mut self, addr: i64, trytes: impl ExactSizeIterator<Item = i64>) {
            self.check(addr);
            self.check(addr + trytes.len() as i64 - 1);
            self.ram.dma_in(addr, trytes)
        }
        fn mark_code(&mut self, addr: i64) {
            self.check(addr);
            self.ram.mark_code(addr)
        }
        fn code_writes(&self) -> u64 {
            self.ram.code_writes()
        }
        fn code_writes_on(&self, page: i64) -> u64 {
            self.ram.code_writes_on(page)
        }
        fn code_writes_settled_on(&self, page: i64) -> u64 {
            self.ram.code_writes_settled_on(page)
        }
        fn step(
            hart: &mut crate::hart::Hart,
            bus: &mut Bus<Self>,
        ) -> Result<(), crate::hart::Stop> {
            hart.step(bus)
        }
    }

    /// A RAM built for another count of pages than the bus's is refused,
    /// so the bus cannot hand it a page past its own.
    #[test]
    #[should_panic(expected = "a RAM of 4 pages for a bus of 5")]
    fn a_ram_of_another_size_is_refused() {
        Bus::with_ram(5, &[0], OnlyItsOwn { ram: TryteRam::default(), pages: 4 });
    }

    /// A block command whose list is not in RAM or on the boot page
    /// fails at once, as before, without the bus asking its RAM about
    /// the list's address.
    #[test]
    fn a_block_list_off_ram_is_not_looked_up_in_the_ram() {
        use crate::block::{MemoryDisk, block_addr};
        for list in [CONSOLE_PAGE * PAGE, 6 * PAGE] {
            let mut bus = OnlyItsOwn::bus(5);
            let ctx = &mut Context::new(0);
            bus.block.disk = Some(Box::new(MemoryDisk::new(2)));
            bus.write(ctx, block_addr(0), 3, list).unwrap(); // LIST
            bus.write(ctx, block_addr(-3), 3, 1).unwrap(); // COUNT
            bus.write(ctx, block_addr(3), 3, BLOCK_READ).unwrap(); // COMMAND
            assert!(bus.block.finished && bus.block.done_at().is_none(), "failed at once");
        }
    }

    /// A loader's write off the boot page and RAM has nothing behind it:
    /// the bus drops it rather than hand the address to its RAM.
    #[test]
    fn a_poke_off_ram_is_dropped() {
        let mut bus = OnlyItsOwn::bus(5);
        for addr in [CONSOLE_PAGE * PAGE, 6 * PAGE, -40 * PAGE] {
            bus.poke(addr, 1);
        }
        bus.poke(0, 5);
        bus.poke(PAGE, 7);
        assert_eq!((bus.peek(0, 1), bus.peek(PAGE, 1)), (Some(5), Some(7)));
    }

    /// A poke lands up to the very edges of the boot page and RAM: the
    /// lowest tryte of the boot page and the highest of RAM hold what is
    /// poked there, and the trytes just past them are dropped.
    #[test]
    fn a_poke_lands_up_to_the_edges_of_the_boot_page_and_ram() {
        let mut bus = OnlyItsOwn::bus(5);
        let (low, high) = (-HALF_PAGE, 5 * PAGE + HALF_PAGE);
        for addr in [low - 1, low, high, high + 1] {
            bus.poke(addr, 4);
        }
        assert_eq!((bus.peek(low, 1), bus.peek(high, 1)), (Some(4), Some(4)));
    }
}
