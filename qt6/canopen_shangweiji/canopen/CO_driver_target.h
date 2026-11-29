#ifndef SERIAL_WAVE_CO_DRIVER_TARGET_H
#define SERIAL_WAVE_CO_DRIVER_TARGET_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define CO_CONFIG_SDO_CLI CO_CONFIG_SDO_CLI_ENABLE
#define CO_CONFIG_FIFO CO_CONFIG_FIFO_ENABLE
#define CO_CONFIG_HB_CONS CO_CONFIG_HB_CONS_ENABLE
#define CO_CONFIG_EM 0

#define CO_LITTLE_ENDIAN
#define CO_SWAP_16(value) (value)
#define CO_SWAP_32(value) (value)
#define CO_SWAP_64(value) (value)

typedef uint_fast8_t bool_t;
typedef float float32_t;
typedef double float64_t;

typedef struct {
    uint16_t ident;
    uint8_t length;
    uint8_t data[8];
} CanopenRxFrame;

#define CO_CANrxMsg_readIdent(msg) (((const CanopenRxFrame*)(msg))->ident)
#define CO_CANrxMsg_readDLC(msg) (((const CanopenRxFrame*)(msg))->length)
#define CO_CANrxMsg_readData(msg) (((const CanopenRxFrame*)(msg))->data)

typedef struct {
    uint16_t ident;
    uint16_t mask;
    void* object;
    void (*CANrx_callback)(void* object, void* message);
} CO_CANrx_t;

typedef struct {
    uint16_t ident;
    uint8_t DLC;
    uint8_t data[8];
    bool_t bufferFull;
    bool_t syncFlag;
} CO_CANtx_t;

typedef struct {
    void* CANptr;
    CO_CANrx_t* rxArray;
    CO_CANtx_t* txArray;
    uint16_t rxSize;
    uint16_t txSize;
    uint16_t CANerrorStatus;
    bool_t CANnormal;
} CO_CANmodule_t;

// Qt receive callbacks, transmit requests and processing timers share one thread.
#define CO_LOCK_CAN_SEND(module) ((void)(module))
#define CO_UNLOCK_CAN_SEND(module) ((void)(module))
#define CO_LOCK_EMCY(module) ((void)(module))
#define CO_UNLOCK_EMCY(module) ((void)(module))
#define CO_LOCK_OD(module) ((void)(module))
#define CO_UNLOCK_OD(module) ((void)(module))
#define CO_MemoryBarrier() ((void)0)
#define CO_FLAG_READ(flag) ((flag) != NULL)
#define CO_FLAG_SET(flag) ((flag) = (void*)1)
#define CO_FLAG_CLEAR(flag) ((flag) = NULL)

#endif
