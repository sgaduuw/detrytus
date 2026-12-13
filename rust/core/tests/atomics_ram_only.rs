//! `lr`, `sc` and the AMOs are RAM-only (isa.md 7.9): through the
//! `Memory` trait, a device page or the boot page is an access fault,
//! raised before the device sees anything, and an `sc` that fails raises
//! none.

use detrytus_core::bus::{Access, Bus, BusError, CONSOLE_IN, PAGE};
use detrytus_core::memory::{Context, Memory};

const RAM: i64 = PAGE;
const BOOT: i64 = 3;

fn bus_with_input() -> Bus {
    let mut bus = Bus::new(4);
    bus.console.input.push_back(97);
    bus
}

/// Console input still holds its character: nothing read it.
fn untouched(bus: &mut Bus) {
    let ctx = &mut Context::new(0);
    assert_eq!(bus.read(ctx, CONSOLE_IN, 3, Access::Load), Ok(97));
}

#[test]
fn lr_on_a_device_or_the_boot_page_faults_without_reserving() {
    for addr in [CONSOLE_IN, BOOT] {
        let mut bus = bus_with_input();
        let ctx = &mut Context::new(0);
        assert_eq!(bus.load_reserved(ctx, addr), Err(BusError::Fault(addr)));
        assert!(!bus.holds_reservation(ctx), "{addr}: a fault reserves nothing");
        if addr == CONSOLE_IN {
            untouched(&mut bus);
        }
    }
}

#[test]
fn an_amo_on_a_device_or_the_boot_page_faults_before_any_access() {
    for addr in [CONSOLE_IN, BOOT] {
        let mut bus = bus_with_input();
        let ctx = &mut Context::new(0);
        assert_eq!(bus.update(ctx, addr, |old| old + 1), Err(BusError::Fault(addr)));
        if addr == CONSOLE_IN {
            untouched(&mut bus);
        }
    }
}

#[test]
fn an_sc_whose_reservation_holds_but_whose_word_is_not_ram_faults() {
    // lr of a RAM word, then an sc that reaches another word, as after a
    // page table change that moves the virtual address.
    for addr in [CONSOLE_IN, BOOT] {
        let mut bus = bus_with_input();
        let ctx = &mut Context::new(0);
        bus.load_reserved(ctx, RAM).unwrap();
        assert_eq!(bus.store_conditional(ctx, addr, 5), Err(BusError::Fault(addr)));
        assert!(!bus.holds_reservation(ctx), "the sc used the reservation up");
    }
}

#[test]
fn an_sc_that_fails_never_faults() {
    for addr in [CONSOLE_IN, BOOT] {
        let mut bus = bus_with_input();
        let ctx = &mut Context::new(0);
        assert_eq!(bus.store_conditional(ctx, addr, 5), Ok(false));
        if addr == CONSOLE_IN {
            untouched(&mut bus);
        }
    }
}

#[test]
fn ram_atomics_still_work() {
    let mut bus = Bus::new(4);
    let ctx = &mut Context::new(0);
    bus.write(ctx, RAM, 3, 10).unwrap();
    assert_eq!(bus.update(ctx, RAM, |old| old + 5), Ok(10));
    assert_eq!(bus.load_reserved(ctx, RAM), Ok(15));
    assert_eq!(bus.store_conditional(ctx, RAM, 7), Ok(true));
}
