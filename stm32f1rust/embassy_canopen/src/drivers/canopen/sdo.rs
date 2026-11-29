//! 用 canopen-rs 的状态机完成快速或分段 SDO。

use canopen_rs::{
    Address, DataType, Error, NodeId, Value,
    sdo::{SdoClient, SdoEvent, SdoPayload},
};

use super::{CanopenError, sdo_transport::SdoTransport};

pub(crate) struct Sdo<'a> {
    transport: &'a SdoTransport,
}

impl<'a> Sdo<'a> {
    pub(super) const fn new(transport: &'a SdoTransport) -> Self {
        Self { transport }
    }

    /// 读取远程对象，根据设备的应答继续快速或分段传输。
    pub(crate) async fn read(
        &self,
        node: NodeId,
        address: Address,
        data_type: DataType,
    ) -> Result<Value, CanopenError> {
        let mut client = SdoClient::new(node);
        let request = client.read(address, data_type);
        self.transfer(node, address, client, request)
            .await?
            .ok_or(CanopenError::Protocol(Error::UnexpectedCommand))
    }

    /// 写入远程对象，由库按值的大小选择传输方式。
    pub(crate) async fn write(
        &self,
        node: NodeId,
        address: Address,
        value: Value,
    ) -> Result<(), CanopenError> {
        let mut client = SdoClient::new(node);
        let request = client.write(address, value);
        self.transfer(node, address, client, request)
            .await
            .map(|_| ())
    }

    async fn transfer(
        &self,
        node: NodeId,
        address: Address,
        mut client: SdoClient,
        mut request: SdoPayload,
    ) -> Result<Option<Value>, CanopenError> {
        // 整笔传输持有同一个会话，分段之间也不会让出 SDO 通道。
        let mut session = self.transport.begin(node, address).await?;
        loop {
            let response = session.exchange(&request).await?;
            match client.on_response(&response) {
                SdoEvent::Send(next) => request = next,
                SdoEvent::Complete(value) => return Ok(value),
                SdoEvent::Aborted(code) => return Err(CanopenError::Abort(code)),
            }
        }
    }
}
