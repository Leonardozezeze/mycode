/*
 * CANopenNode CAN driver for the Embassy CAN link.
 *
 * @file        CO_driver.c
 * @ingroup     CO_driver
 * @author      Janez Paternoster
 * @copyright   2004 - 2020 Janez Paternoster
 *
 * This file is part of <https://github.com/CANopenNode/CANopenNode>, a CANopen Stack.
 *
 * Licensed under the Apache License, Version 2.0 (the "License"); you may not use this
 * file except in compliance with the License. You may obtain a copy of the License at
 *
 *     http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software distributed under the License is
 * distributed on an "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and limitations under the License.
 */

#include "301/CO_driver.h"

#include <string.h>

#define CAN_ID_MASK  0x07FFU
#define CAN_RTR_FLAG 0x0800U

/* The Rust bridge returns zero on success, one on backpressure and -1 for an invalid frame. */
enum {
    EMBASSY_TX_QUEUED = 0,
    EMBASSY_TX_FULL = 1,
};
extern int32_t rust_can_try_send(uint16_t id, uint8_t dlc, const uint8_t* data);

void
CO_CANsetConfigurationMode(void* CANptr) {
    /* Embassy owns the hardware configuration. */
    (void)CANptr;
}

void
CO_CANsetNormalMode(CO_CANmodule_t* CANmodule) {
    CANmodule->CANnormal = true;
}

CO_ReturnError_t
CO_CANmodule_init(CO_CANmodule_t* CANmodule, void* CANptr, CO_CANrx_t rxArray[], uint16_t rxSize, CO_CANtx_t txArray[],
                  uint16_t txSize, uint16_t CANbitRate) {
    /* The Rust board configuration sets the bitrate. */
    (void)CANptr;
    (void)CANbitRate;
    if (CANmodule == NULL || rxArray == NULL || txArray == NULL) {
        return CO_ERROR_ILLEGAL_ARGUMENT;
    }

    CANmodule->rxArray = rxArray;
    CANmodule->rxSize = rxSize;
    CANmodule->txArray = txArray;
    CANmodule->txSize = txSize;
    CANmodule->CANerrorStatus = 0;
    CANmodule->CANnormal = false;
    CANmodule->firstCANtxMessage = true;
    CANmodule->CANtxCount = 0U;

    for (uint16_t i = 0U; i < rxSize; i++) {
        rxArray[i].ident = 0U;
        rxArray[i].mask = 0xFFFFU;
        rxArray[i].object = NULL;
        rxArray[i].CANrx_callback = NULL;
    }
    for (uint16_t i = 0U; i < txSize; i++) {
        txArray[i].bufferFull = false;
    }

    return CO_ERROR_NO;
}

void
CO_CANmodule_disable(CO_CANmodule_t* CANmodule) {
    if (CANmodule != NULL) {
        CANmodule->CANnormal = false;
    }
}

CO_ReturnError_t
CO_CANrxBufferInit(CO_CANmodule_t* CANmodule, uint16_t index, uint16_t ident, uint16_t mask, bool_t rtr, void* object,
                   void (*CANrx_callback)(void* object, void* message)) {
    if (CANmodule == NULL || index >= CANmodule->rxSize || object == NULL || CANrx_callback == NULL) {
        return CO_ERROR_ILLEGAL_ARGUMENT;
    }

    CO_CANrx_t* buffer = &CANmodule->rxArray[index];
    buffer->ident = (ident & CAN_ID_MASK) | (rtr ? CAN_RTR_FLAG : 0U);
    buffer->mask = (mask & CAN_ID_MASK) | CAN_RTR_FLAG;
    buffer->object = object;
    buffer->CANrx_callback = CANrx_callback;
    return CO_ERROR_NO;
}

CO_CANtx_t*
CO_CANtxBufferInit(CO_CANmodule_t* CANmodule, uint16_t index, uint16_t ident, bool_t rtr, uint8_t noOfBytes,
                   bool_t syncFlag) {
    /* The Rust transmit bridge accepts standard data frames. */
    if (CANmodule == NULL || index >= CANmodule->txSize || ident > CAN_ID_MASK || rtr || noOfBytes > 8U) {
        return NULL;
    }

    CO_CANtx_t* buffer = &CANmodule->txArray[index];
    if (buffer->bufferFull) {
        buffer->bufferFull = false;
        CANmodule->CANtxCount--;
    }
    buffer->ident = ident;
    buffer->DLC = noOfBytes;
    buffer->syncFlag = syncFlag;
    return buffer;
}

static int32_t
enqueue_frame(CO_CANmodule_t* CANmodule, const CO_CANtx_t* buffer, const uint8_t* data) {
    int32_t status = rust_can_try_send(buffer->ident, buffer->DLC, data);
    if (status == EMBASSY_TX_QUEUED) {
        CANmodule->firstCANtxMessage = false;
    }
    return status;
}

CO_ReturnError_t
CO_CANsend(CO_CANmodule_t* CANmodule, CO_CANtx_t* buffer) {
    if (CANmodule == NULL || buffer == NULL) {
        return CO_ERROR_ILLEGAL_ARGUMENT;
    }
    if (!CANmodule->CANnormal) {
        return CO_ERROR_INVALID_STATE;
    }
    if (buffer->bufferFull) {
        if (!CANmodule->firstCANtxMessage) {
            CANmodule->CANerrorStatus |= CO_CAN_ERRTX_OVERFLOW;
        }
        return CO_ERROR_TX_OVERFLOW;
    }

    if (CANmodule->CANtxCount == 0U) {
        int32_t status = enqueue_frame(CANmodule, buffer, buffer->data);
        if (status != EMBASSY_TX_FULL) {
            return status == EMBASSY_TX_QUEUED ? CO_ERROR_NO : CO_ERROR_ILLEGAL_ARGUMENT;
        }
    }

    memcpy(buffer->pendingData, buffer->data, buffer->DLC);
    buffer->bufferFull = true;
    CANmodule->CANtxCount++;
    return CO_ERROR_NO;
}

void
CO_CANclearPendingSyncPDOs(CO_CANmodule_t* CANmodule) {
    /* Only frames that still belong to the C driver can be removed here. */
    for (uint16_t i = 0U; i < CANmodule->txSize && CANmodule->CANtxCount != 0U; i++) {
        CO_CANtx_t* buffer = &CANmodule->txArray[i];
        if (buffer->bufferFull && buffer->syncFlag) {
            buffer->bufferFull = false;
            CANmodule->CANtxCount--;
            CANmodule->CANerrorStatus |= CO_CAN_ERRTX_PDO_LATE;
        }
    }
}

void
CO_CANmodule_process(CO_CANmodule_t* CANmodule) {
    if (!CANmodule->CANnormal) {
        return;
    }

    for (uint16_t i = 0U; i < CANmodule->txSize && CANmodule->CANtxCount != 0U; i++) {
        CO_CANtx_t* buffer = &CANmodule->txArray[i];
        if (buffer->bufferFull) {
            int32_t status = enqueue_frame(CANmodule, buffer, buffer->pendingData);
            if (status == EMBASSY_TX_FULL) {
                break;
            }
            buffer->bufferFull = false;
            CANmodule->CANtxCount--;
        }
    }
}
