#include "CANopen.h"
#include "OD.h"
#include <string.h>

static CO_t *active_co;
static OD_PERSIST_COMM_t default_comm;
static OD_RAM_t default_comm_ram;
static bool have_od_defaults;

int32_t canopen_init(uint8_t node_id, uint16_t bitrate_kbps)
{
    if (active_co != NULL)
    {
        CO_CANmodule_disable(active_co->CANmodule);
        active_co = NULL;
    }

    if (!have_od_defaults)
    {
        default_comm = OD_PERSIST_COMM;
        default_comm_ram = OD_RAM;
        have_od_defaults = true;
    }
    else
    {
        OD_PERSIST_COMM = default_comm;
        OD_RAM = default_comm_ram;
    }

    CO_t *co = CO_new(NULL, NULL);
    if (co == NULL)
    {
        return CO_ERROR_OUT_OF_MEMORY;
    }

    CO_ReturnError_t result = CO_CANinit(co, NULL, bitrate_kbps);
    if (result != CO_ERROR_NO)
    {
        return result;
    }

    result = CO_CANopenInit(co, NULL, NULL, OD, NULL,
                            0U, default_comm.x1017_producerHeartbeatTime,
                            1000U, 500U, false, node_id, NULL);
    if (result == CO_ERROR_NO)
    {
        result = CO_CANopenInitPDO(co, co->em, OD, node_id, NULL);
    }
    if (result == CO_ERROR_NO)
    {
        CO_CANsetNormalMode(co->CANmodule);
        active_co = co;
    }
    return result;
}

uint8_t canopen_process(uint32_t elapsed_us)
{
    CO_NMT_reset_cmd_t reset = CO_process(active_co, false, elapsed_us, NULL);
    if (reset == CO_RESET_NOT)
    {
        CO_process_RPDO(active_co, false, elapsed_us, NULL);
        OD_APP.x2001_pdoTestEcho = OD_APP.x2000_pdoTestInput;
        CO_process_TPDO(active_co, false, elapsed_us, NULL);
    }
    return (uint8_t)reset;
}

void canopen_receive(uint16_t id, uint8_t dlc, const uint8_t *data)
{
    if (active_co == NULL || id > 0x7FFU || dlc > 8U || data == NULL)
    {
        return;
    }

    CO_CANmodule_t *module = active_co->CANmodule;
    if (!module->CANnormal)
    {
        return;
    }

    CO_CANrxMsg_t message = {.ident = id, .DLC = dlc};
    memcpy(message.data, data, dlc);

    for (uint16_t i = 0; i < module->rxSize; i++)
    {
        CO_CANrx_t *entry = &module->rxArray[i];
        if (entry->CANrx_callback != NULL && ((message.ident ^ entry->ident) & entry->mask) == 0U)
        {
            entry->CANrx_callback(entry->object, &message);
            break;
        }
    }
}
