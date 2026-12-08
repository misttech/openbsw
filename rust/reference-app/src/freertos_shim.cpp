// Copyright 2026 Mist Tecnologia LTDA. All rights reserved.
// SPDX-License-Identifier: Apache-2.0

// The shim between the Rust reference application and the platform, which stays C and
// C++: the FreeRTOS kernel and the STM32 drivers.
//
// Rust does not depend on the platform's headers or on generated bindings: this file owns
// every kernel object (task stacks and control blocks) and BSP object (the FDCAN device)
// the application needs and exports `cpp_`-prefixed functions that take and return plain
// scalars. Each function is argument marshalling plus one call; the state machines live
// in Rust, which exports the `rust_`-prefixed callbacks. rust/freertos-ffi declares both
// sides.
//
// It also stands in for the parts of the platform's main.cpp that are not the
// application: SystemInit and the static BSP object.

#include "FreeRTOS.h"
#include "bsp/uart/UartConfig.h"
#include "can/FdCanDevice.h"
#include "clock/clockConfig.h"
#include "freertos_tasks_c_additions.h"
#include "lifecycle/StaticBsp.h"
#include "mcu/mcu.h"
#include "task.h"
#include "timers.h"
#include "watchdog/Watchdog.h"

#include <cstddef>
#include <cstdint>
#include <cstring>

extern "C"
{
// Callbacks into Rust.
void rust_main(void);
void rust_async_initialized(void);
void rust_async_idle_hook(void);
void rust_async_enter_task(size_t taskIdx);
void rust_async_leave_task(size_t taskIdx);
void rust_can_isr_rx(void);
void rust_fdcan_frame_sent(void);
}

namespace
{
// The tasks of app.cpp: one per async context of async/Config.h, in context order, and
// the timer task after them. Context 0 is the idle task.
constexpr size_t OS_TASK_COUNT   = static_cast<size_t>(ASYNC_CONFIG_TASK_COUNT) + 1U;
constexpr size_t TIMER_TASK      = static_cast<size_t>(ASYNC_CONFIG_TASK_COUNT);
constexpr size_t STACK_SIZE      = 1024U * 2U;
constexpr size_t TIMER_STACK_SIZE = 1024U * 1U;
constexpr size_t STACK_DEPTH     = STACK_SIZE / sizeof(StackType_t);
constexpr size_t TIMER_STACK_DEPTH = TIMER_STACK_SIZE / sizeof(StackType_t);

StackType_t idleStack[STACK_DEPTH];
StackType_t backgroundStack[STACK_DEPTH];
StackType_t bspStack[STACK_DEPTH];
StackType_t udsStack[STACK_DEPTH];
StackType_t demoStack[STACK_DEPTH];
StackType_t ethernetStack[STACK_DEPTH];
StackType_t canStack[STACK_DEPTH];
StackType_t sysadminStack[STACK_DEPTH];
// safety_task_stackSize of app/appConfig.h, aligned as app.cpp aligns it.
alignas(32) StackType_t safetyStack[STACK_DEPTH];
StackType_t timerStack[TIMER_STACK_DEPTH];

StackType_t* const stacks[OS_TASK_COUNT] = {
    idleStack,
    backgroundStack, // TASK_BACKGROUND
    bspStack,        // TASK_BSP
    udsStack,        // TASK_UDS
    demoStack,       // TASK_DEMO
    ethernetStack,   // TASK_ETHERNET
    canStack,        // TASK_CAN
    sysadminStack,   // TASK_SYSADMIN
    safetyStack,     // TASK_SAFETY
    timerStack,
};
uint32_t const stackDepths[OS_TASK_COUNT] = {
    STACK_DEPTH,
    STACK_DEPTH,
    STACK_DEPTH,
    STACK_DEPTH,
    STACK_DEPTH,
    STACK_DEPTH,
    STACK_DEPTH,
    STACK_DEPTH,
    STACK_DEPTH,
    TIMER_STACK_DEPTH,
};
static_assert(TASK_SAFETY == 8, "the stack table follows the contexts of async/Config.h");

StaticTask_t tasks[OS_TASK_COUNT];
TaskHandle_t taskHandles[ASYNC_CONFIG_TASK_COUNT];

// FDCAN1 configuration for STM32G474RE, of the platform's systems/CanSystem.cpp.
// FDCAN1: PA11 (RX, AF9), PA12 (TX, AF9), 500 kbit/s @ 170 MHz
// NBTP: NSJW=1TQ, NBS1=14TQ, NBS2=2TQ, NBRP=20 -> 500 kbit/s
::bios::FdCanDevice::Config const fdcan1Config = {
    FDCAN1,  // baseAddress
    20U,     // prescaler (170 MHz / 20 = 8.5 MHz -> 17 TQ @ 500k)
    13U,     // nts1 (14 TQ - 1)
    1U,      // nts2 (2 TQ - 1)
    0U,      // nsjw (1 TQ - 1)
    500000U, // baudrate (8.5 MHz / 17 TQ)
    GPIOA,   // rxGpioPort
    11U,     // rxPin
    9U,      // rxAf (AF9 = FDCAN1)
    GPIOA,   // txGpioPort
    12U,     // txPin
    9U,      // txAf (AF9 = FDCAN1)
};

::bios::FdCanDevice fdcan1(fdcan1Config, ::etl::delegate<void()>::create<&rust_fdcan_frame_sent>());

// The values rust/bsp-stm32 uses for the registers and interrupts it names.
static_assert(FDCAN_IR_RF0N == 0x1U, "update IR_RF0N in bsp-stm32");
static_assert(FDCAN_IR_TC == 0x80U, "update IR_TC in bsp-stm32");
static_assert(FDCAN_IE_RF0NE == 0x1U, "update IE_RF0NE in bsp-stm32");
static_assert(FDCAN_ILE_EINT0 == 0x1U, "update ILE_EINT0 in bsp-stm32");
static_assert(FDCAN1_IT0_IRQn == 21, "update FDCAN1_IT0_IRQN in bsp-stm32");
static_assert(FDCAN1_IT1_IRQn == 22, "update FDCAN1_IT1_IRQN in bsp-stm32");
static_assert(::bios::FdCanDevice::RX_QUEUE_SIZE <= 255U, "a frame index is a uint8_t");
} // namespace

namespace platform
{
StaticBsp staticBsp;

StaticBsp& getStaticBsp() { return staticBsp; }
} // namespace platform

extern "C"
{
// Startup: from the platform's main.cpp.

void SystemInit()
{
    configurePll();

    // LED ON: PA5 = LD2 (output push-pull)
    static constexpr uint8_t LED_PIN = 5U;
    RCC->AHB2ENR |= RCC_AHB2ENR_GPIOAEN;
    GPIOA->MODER &= ~(3U << (LED_PIN * 2U));
    GPIOA->MODER |= (1U << (LED_PIN * 2U)); // GPIO output mode
    GPIOA->BSRR = (1U << LED_PIN);

    // Early USART2 TX (PA2 AF7, 115200 @ 170 MHz), usable before the BSP
    // UART driver is initialized.
    // BRR = 170 000 000 / 115 200 = 1475.69 -> 1476
    static constexpr uint8_t USART_TX_PIN             = 2U;
    static constexpr uint8_t USART_TX_AF              = 7U; // AF7 = USART2_TX on PA2
    static constexpr uint32_t USART_BRR_115200_170MHZ = 1476U;

    RCC->APB1ENR1 |= RCC_APB1ENR1_USART2EN;
    (void)RCC->APB1ENR1; // Read-back for clock propagation
    (void)RCC->APB1ENR1;
    GPIOA->MODER &= ~(3U << (USART_TX_PIN * 2U));
    GPIOA->MODER |= (2U << (USART_TX_PIN * 2U)); // Alternate function mode
    GPIOA->AFR[0] &= ~(0xFU << (USART_TX_PIN * 4U));
    GPIOA->AFR[0] |= (static_cast<uint32_t>(USART_TX_AF) << (USART_TX_PIN * 4U));
    USART2->CR1 = 0;
    USART2->CR2 = 0;
    USART2->CR3 = 0;
    USART2->BRR = USART_BRR_115200_170MHZ;
    USART2->CR1 = USART_CR1_TE | USART_CR1_UE;
    while ((USART2->ISR & USART_ISR_TEACK) == 0) {} // Wait for TX enable ack
}

// Tasks

void cpp_task_create(
    uint32_t context, char const* name, uint32_t priority, TaskFunction_t entry, void* arg)
{
    taskHandles[context] = xTaskCreateStatic(
        entry, name, stackDepths[context], arg, priority, stacks[context], &tasks[context]);
}

void cpp_task_init_idle_handle(void) { taskHandles[0] = xTaskGetIdleTaskHandle(); }

uint32_t cpp_task_stack_size(uint32_t context)
{
    return stackDepths[context] * static_cast<uint32_t>(sizeof(BaseType_t));
}

uint32_t cpp_task_stack_unused(uint32_t context)
{
    return static_cast<uint32_t>(uxTaskGetStackHighWaterMark(taskHandles[context]))
           * static_cast<uint32_t>(sizeof(StackType_t));
}

uint32_t cpp_timer_task_stack_unused(void)
{
    return static_cast<uint32_t>(uxTaskGetStackHighWaterMark(xTimerGetTimerDaemonTaskHandle()))
           * static_cast<uint32_t>(sizeof(StackType_t));
}

void cpp_task_notify(uint32_t context, uint32_t mask)
{
    xTaskNotify(taskHandles[context], mask, eSetBits);
}

bool cpp_task_notify_from_isr(uint32_t context, uint32_t mask)
{
    BaseType_t higherPriorityTaskWoken = pdFALSE;
    xTaskNotifyFromISR(taskHandles[context], mask, eSetBits, &higherPriorityTaskWoken);
    return higherPriorityTaskWoken != pdFALSE;
}

bool cpp_task_notify_wait(uint32_t clearOnExit, uint32_t ticks, uint32_t* value)
{
    return xTaskNotifyWait(0U, clearOnExit, value, ticks) != 0;
}

uint32_t cpp_current_task_number(void)
{
    return static_cast<uint32_t>(uxTaskGetTaskNumber(xTaskGetCurrentTaskHandle()));
}

void cpp_task_suspend(uint32_t context) { vTaskSuspend(taskHandles[context]); }

void cpp_task_resume(uint32_t context) { vTaskResume(taskHandles[context]); }

void cpp_start_scheduler(void) { vTaskStartScheduler(); }

void cpp_yield_from_isr(void) { portYIELD_FROM_ISR(pdTRUE); }

// The kernel's hooks: FreeRTOSConfig.h makes the kernel call them.

void asyncInitialized(void) { rust_async_initialized(); }

void asyncEnterTask(size_t taskIdx) { rust_async_enter_task(taskIdx); }

void asyncLeaveTask(size_t taskIdx) { rust_async_leave_task(taskIdx); }

void vApplicationIdleHook(void) { rust_async_idle_hook(); }

void vApplicationGetIdleTaskMemory(
    StaticTask_t** ppxIdleTaskTCBBuffer,
    StackType_t** ppxIdleTaskStackBuffer,
    uint32_t* pulIdleTaskStackSize)
{
    *ppxIdleTaskTCBBuffer   = &tasks[0];
    *ppxIdleTaskStackBuffer = stacks[0];
    *pulIdleTaskStackSize   = stackDepths[0];
}

void vApplicationGetTimerTaskMemory(
    StaticTask_t** ppxTimerTaskTCBBuffer,
    StackType_t** ppxTimerTaskStackBuffer,
    uint32_t* pulTimerTaskStackSize)
{
    *ppxTimerTaskTCBBuffer   = &tasks[TIMER_TASK];
    *ppxTimerTaskStackBuffer = stacks[TIMER_TASK];
    *pulTimerTaskStackSize   = stackDepths[TIMER_TASK];
}

// Board support

void cpp_static_bsp_init(void) { ::platform::staticBsp.init(); }

void cpp_uart_init(void) { bsp::Uart::getInstance(bsp::Uart::Id::TERMINAL).init(); }

bool cpp_uart_wait_for_tx_ready(void)
{
    return bsp::Uart::getInstance(bsp::Uart::Id::TERMINAL).waitForTxReady();
}

void cpp_watchdog_enable(uint32_t timeoutMs) { ::safety::bsp::Watchdog::enableWatchdog(timeoutMs); }

void cpp_watchdog_service(void) { ::safety::bsp::Watchdog::serviceWatchdog(); }

bool cpp_watchdog_is_reset_from_watchdog(void)
{
    return ::safety::bsp::Watchdog::isResetFromWatchdog();
}

void cpp_watchdog_clear_reset_flag(void) { ::safety::bsp::Watchdog::clearResetFlag(); }

// FDCAN1

bool cpp_fdcan_init(void) { return fdcan1.init(); }

bool cpp_fdcan_start(void) { return fdcan1.start(); }

void cpp_fdcan_stop(void) { fdcan1.stop(); }

bool cpp_fdcan_transmit(uint32_t id, uint8_t length, uint8_t const* data, bool txInterruptNeeded)
{
    return fdcan1.transmit(::can::CANFrame(id, data, length), txInterruptNeeded);
}

uint8_t cpp_fdcan_receive_isr(void) { return fdcan1.receiveISR(nullptr); }

void cpp_fdcan_transmit_isr(void) { fdcan1.transmitISR(); }

bool cpp_fdcan_is_bus_off(void) { return fdcan1.isBusOff(); }

uint32_t cpp_fdcan_baudrate(void) { return fdcan1.getBaudrate(); }

uint8_t cpp_fdcan_rx_count(void) { return fdcan1.getRxCount(); }

void cpp_fdcan_rx_frame(uint8_t index, uint32_t* id, uint8_t* length, uint8_t* data)
{
    ::can::CANFrame const& frame = fdcan1.getRxFrame(index);
    *id                          = frame.getId();
    *length                      = frame.getPayloadLength();
    (void)memcpy(data, frame.getPayload(), frame.getPayloadLength());
}

void cpp_fdcan_clear_rx_queue(void) { fdcan1.clearRxQueue(); }

void cpp_fdcan_enable_rx_interrupt(void) { fdcan1.enableRxInterrupt(); }

void cpp_fdcan_disable_rx_interrupt(void) { fdcan1.disableRxInterrupt(); }

uint32_t cpp_fdcan_read_ir(void) { return FDCAN1->IR; }

void cpp_fdcan_write_ie(uint32_t value) { FDCAN1->IE = value; }

void cpp_fdcan_write_ils(uint32_t value) { FDCAN1->ILS = value; }

void cpp_fdcan_write_ile(uint32_t value) { FDCAN1->ILE = value; }

void cpp_nvic_set_priority(int32_t irq, uint32_t priority)
{
    NVIC_SetPriority(static_cast<IRQn_Type>(irq), priority);
}

void cpp_nvic_clear_pending_irq(int32_t irq) { NVIC_ClearPendingIRQ(static_cast<IRQn_Type>(irq)); }

void cpp_nvic_enable_irq(int32_t irq) { NVIC_EnableIRQ(static_cast<IRQn_Type>(irq)); }

// The FDCAN1 interrupt handlers of the platform's os/isr/isr_can.cpp call these.

void call_can_isr_RX(void) { rust_can_isr_rx(); }

void call_can_isr_TX(void)
{
    // Not used - all interrupts routed to IT0
}
} // extern "C"

int main()
{
    rust_main();
    return 1;
}
