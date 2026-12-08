// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

//! The CAN system of the NUCLEO-G474RE, ported from the platform's
//! `systems/CanSystem.cpp` and `systems/ICanSystem.h`: owns the FDCAN1 transceiver,
//! opens it at its run level and routes the FDCAN1 interrupt to it.

use core::sync::atomic::{AtomicBool, Ordering};

use openbsw_async::{ContextType, Lock, QueueNode, Runnable, TimeUnit, Timeout};
use openbsw_async_freertos::{LockType, enter_isr_group, leave_isr_group};
use openbsw_bsp_stm32::{FdCanTransceiver, fdcan};
use openbsw_cpp2can::CanTransceiver;
use openbsw_lifecycle::{ComponentBase, LifecycleComponent};

use crate::config::{ISR_GROUP_CAN, busid};

/// NVIC priority for the FDCAN1 interrupt lines. Under FreeRTOS it must not be numerically
/// lower than `configLIBRARY_MAX_SYSCALL_INTERRUPT_PRIORITY` (0x06 in
/// `FreeRtosPlatformConfig.h`), so the ISRs can safely use FromISR APIs.
const FDCAN_IRQ_PRIORITY: u32 = 6;
/// How often completed transmissions are polled for, in milliseconds.
const TX_POLL_PERIOD_MS: u32 = 50;

/// Hands the frames the interrupt queued to the listeners, once enabled.
struct CanRxRunnable {
    transceiver0: &'static FdCanTransceiver,
    enabled: AtomicBool,
    node: QueueNode<dyn Runnable>,
}

impl Runnable for CanRxRunnable {
    fn execute(&self) {
        if self.enabled.load(Ordering::Relaxed) {
            self.transceiver0.receive_task();
        }
    }

    fn node(&self) -> &QueueNode<dyn Runnable> {
        &self.node
    }
}

/// Processes TX completion in task context.
struct CanTxRunnable {
    node: QueueNode<dyn Runnable>,
}

impl Runnable for CanTxRunnable {
    fn execute(&self) {
        // The ISR dispatches here via async::execute after TC fires. poll_tx_callback
        // checks the TX queue and invokes the sent listener of each completed frame.
        FdCanTransceiver::poll_tx_callback(usize::from(busid::CAN_0));
    }

    fn node(&self) -> &QueueNode<dyn Runnable> {
        &self.node
    }
}

/// The CAN component.
pub struct CanSystem {
    base: ComponentBase,
    context: ContextType,
    transceiver0: &'static FdCanTransceiver,
    can_rx_runnable: CanRxRunnable,
    can_tx_runnable: CanTxRunnable,
    can_tx_timeout: Timeout,
}

impl CanSystem {
    /// A CAN system running on `context`, over `transceiver0` (the C++ member is a
    /// separate `static` here, since its runnables keep its address).
    pub const fn new(context: ContextType, transceiver0: &'static FdCanTransceiver) -> Self {
        Self {
            base: ComponentBase::with_context(context),
            context,
            transceiver0,
            can_rx_runnable: CanRxRunnable {
                transceiver0,
                enabled: AtomicBool::new(false),
                node: QueueNode::new(),
            },
            can_tx_runnable: CanTxRunnable { node: QueueNode::new() },
            can_tx_timeout: Timeout::new(),
        }
    }

    /// The transceiver of `bus_id`, if this system has one (`ICanSystem::getCanTransceiver`).
    pub fn can_transceiver(&self, bus_id: u8) -> Option<&'static dyn CanTransceiver> {
        (bus_id == busid::CAN_0).then_some(self.transceiver0 as &'static dyn CanTransceiver)
    }

    /// Dispatches CAN RX processing into the async context. Called from the interrupt.
    pub fn dispatch_rx_task(&'static self) {
        openbsw_async::execute(self.context, &self.can_rx_runnable);
    }

    /// Dispatches CAN TX confirmation processing into the async context.
    pub fn dispatch_tx_task(&'static self) {
        openbsw_async::execute(self.context, &self.can_tx_runnable);
    }

    /// The FDCAN1 interrupt (line 0): drains the hardware RX FIFO into the device's queue
    /// and dispatches the receive task, and lets the device handle a completed
    /// transmission. The port of `call_can_isr_RX`.
    pub fn isr_rx(&'static self) {
        enter_isr_group(ISR_GROUP_CAN);

        let ir = fdcan::read_ir();

        if (ir & fdcan::IR_RF0N) != 0 {
            let _lock = LockType::lock();
            let frames_received = FdCanTransceiver::receive_interrupt(usize::from(busid::CAN_0));
            if frames_received > 0 {
                self.dispatch_rx_task();
            }
        }

        if (ir & fdcan::IR_TC) != 0 {
            FdCanTransceiver::transmit_interrupt(usize::from(busid::CAN_0));
        }

        leave_isr_group(ISR_GROUP_CAN);
    }
}

impl LifecycleComponent for CanSystem {
    fn base(&self) -> &ComponentBase {
        &self.base
    }

    fn init(&'static self) {
        self.transition_done();
    }

    fn run(&'static self) {
        forkpoint::assert_reachable!("lifecycle: the can system runs");
        self.can_rx_runnable.enabled.store(true, Ordering::Relaxed);

        // FdCanDevice::init() configures the accept-all filter (no HW filtering).
        let _ = self.transceiver0.init();
        let _ = self.transceiver0.open();

        // Enable FDCAN IRQs only after the transceiver is open, so the async framework is
        // ready before ISRs fire. Enable RX interrupt only. TCE is managed by FdCanDevice
        // per-TX (enabled before listener TX, disabled by transmitISR).
        fdcan::write_ie(fdcan::IE_RF0NE);
        fdcan::write_ils(0);
        fdcan::write_ile(fdcan::ILE_EINT0);

        fdcan::nvic_set_priority(fdcan::FDCAN1_IT0_IRQN, FDCAN_IRQ_PRIORITY);
        fdcan::nvic_set_priority(fdcan::FDCAN1_IT1_IRQN, FDCAN_IRQ_PRIORITY);
        fdcan::nvic_clear_pending_irq(fdcan::FDCAN1_IT0_IRQN);
        fdcan::nvic_clear_pending_irq(fdcan::FDCAN1_IT1_IRQN);
        fdcan::nvic_enable_irq(fdcan::FDCAN1_IT0_IRQN);
        fdcan::nvic_enable_irq(fdcan::FDCAN1_IT1_IRQN);

        // Schedule periodic TX callback poll. The ISR dispatches the TX runnable via
        // async::execute, but dedup drops repeated dispatches when the runnable is already
        // queued. The periodic timer ensures poll_tx_callback runs within 50 ms regardless
        // of dedup.
        openbsw_async::schedule_at_fixed_rate(
            self.context,
            &self.can_tx_runnable,
            &self.can_tx_timeout,
            TX_POLL_PERIOD_MS,
            TimeUnit::Milliseconds,
        );

        self.transition_done();
    }

    fn shutdown(&'static self) {
        let _ = self.transceiver0.close();
        self.transceiver0.shutdown();

        self.can_rx_runnable.enabled.store(false, Ordering::Relaxed);

        self.transition_done();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU32;
    use std::vec::Vec;

    use freertos_ffi::host::Hooks;
    use openbsw_async::mock::MockAsync;
    use openbsw_cpp2can::State;

    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Call {
        Init,
        Start,
        Stop,
        WriteIe(u32),
        WriteIls(u32),
        WriteIle(u32),
        SetPriority(i32, u32),
        ClearPending(i32),
        EnableIrq(i32),
        ReceiveIsr,
        TransmitIsr,
        ClearRxQueue,
        EnableRxInterrupt,
        YieldFromIsr,
    }

    /// FDCAN1 as the test sees it.
    struct Fdcan {
        calls: Mutex<Vec<Call>>,
        ir: AtomicU32,
    }

    impl Fdcan {
        fn record(&self, call: Call) {
            self.calls.lock().unwrap().push(call);
        }
        fn take(&self) -> Vec<Call> {
            core::mem::take(&mut *self.calls.lock().unwrap())
        }
    }

    impl Hooks for Fdcan {
        fn fdcan_init(&self) -> bool {
            self.record(Call::Init);
            true
        }
        fn fdcan_start(&self) -> bool {
            self.record(Call::Start);
            true
        }
        fn fdcan_stop(&self) {
            self.record(Call::Stop);
        }
        fn fdcan_read_ir(&self) -> u32 {
            self.ir.load(Ordering::Relaxed)
        }
        fn fdcan_write_ie(&self, value: u32) {
            self.record(Call::WriteIe(value));
        }
        fn fdcan_write_ils(&self, value: u32) {
            self.record(Call::WriteIls(value));
        }
        fn fdcan_write_ile(&self, value: u32) {
            self.record(Call::WriteIle(value));
        }
        fn nvic_set_priority(&self, irq: i32, priority: u32) {
            self.record(Call::SetPriority(irq, priority));
        }
        fn nvic_clear_pending_irq(&self, irq: i32) {
            self.record(Call::ClearPending(irq));
        }
        fn nvic_enable_irq(&self, irq: i32) {
            self.record(Call::EnableIrq(irq));
        }
        fn fdcan_receive_isr(&self) -> u8 {
            self.record(Call::ReceiveIsr);
            1
        }
        fn fdcan_transmit_isr(&self) {
            self.record(Call::TransmitIsr);
        }
        fn fdcan_clear_rx_queue(&self) {
            self.record(Call::ClearRxQueue);
        }
        fn fdcan_enable_rx_interrupt(&self) {
            self.record(Call::EnableRxInterrupt);
        }
        fn yield_from_isr(&self) {
            self.record(Call::YieldFromIsr);
        }
    }

    static FDCAN: Fdcan = Fdcan { calls: Mutex::new(Vec::new()), ir: AtomicU32::new(0) };
    const CONTEXT: ContextType = 0;
    static MOCK_ASYNC: MockAsync<1> = MockAsync::new([b"can" as &[u8]]);
    static TRANSCEIVER: FdCanTransceiver =
        FdCanTransceiver::new(&TRANSCEIVER, CONTEXT, busid::CAN_0);
    static CUT: CanSystem = CanSystem::new(CONTEXT, &TRANSCEIVER);

    // One test, since the transceiver is registered for the whole process: the run level
    // opens the bus and enables the interrupt, the interrupt hands frames to the task,
    // and the shutdown closes the bus.
    #[test]
    fn the_can_system_opens_the_bus_and_routes_its_interrupt() {
        let _serial = crate::test_support::serial();
        freertos_ffi::host::install(&FDCAN);
        openbsw_async::set_binding(&MOCK_ASYNC);
        TRANSCEIVER.register();
        assert!(core::ptr::addr_eq(CUT.can_transceiver(busid::CAN_0).unwrap(), &TRANSCEIVER));
        assert!(CUT.can_transceiver(busid::SELFDIAG).is_none());

        CUT.run();
        assert_eq!(TRANSCEIVER.state(), State::Open);
        assert_eq!(
            FDCAN.take(),
            [
                Call::Init,
                Call::Start,
                Call::WriteIe(1),
                Call::WriteIls(0),
                Call::WriteIle(1),
                Call::SetPriority(21, 6),
                Call::SetPriority(22, 6),
                Call::ClearPending(21),
                Call::ClearPending(22),
                Call::EnableIrq(21),
                Call::EnableIrq(22),
            ]
        );
        assert!(MOCK_ASYNC.is_scheduled(&CUT.can_tx_timeout));

        // Nothing pending: the interrupt touches nothing.
        CUT.isr_rx();
        assert_eq!(FDCAN.take(), []);
        // A received frame: the device drains its FIFO and the receive task is dispatched.
        FDCAN.ir.store(fdcan::IR_RF0N, Ordering::Relaxed);
        CUT.isr_rx();
        assert_eq!(FDCAN.take(), [Call::ReceiveIsr]);
        assert!(MOCK_ASYNC.has_runnable(CONTEXT));
        MOCK_ASYNC.run_runnables(CONTEXT);
        assert_eq!(FDCAN.take(), [Call::ClearRxQueue, Call::EnableRxInterrupt]);
        // A completed transmission goes to the device.
        FDCAN.ir.store(fdcan::IR_TC, Ordering::Relaxed);
        CUT.isr_rx();
        assert_eq!(FDCAN.take(), [Call::TransmitIsr]);
        FDCAN.ir.store(0, Ordering::Relaxed);

        CUT.shutdown();
        assert_eq!(TRANSCEIVER.state(), State::Closed);
        assert_eq!(FDCAN.take(), [Call::Stop]);
        // The receive task no longer runs.
        CUT.dispatch_rx_task();
        CUT.dispatch_tx_task();
        MOCK_ASYNC.run_runnables(CONTEXT);
        assert_eq!(FDCAN.take(), []);
        freertos_ffi::host::reset();
    }
}
