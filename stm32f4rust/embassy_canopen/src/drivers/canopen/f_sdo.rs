//! 单帧快速 SDO 读写。

use canopen_rs::{Address, DataType, NodeId, Value, sdo};

use super::{CanopenError, sdo_transport::SdoTransport};

pub(crate) struct FastSdo<'a> {
    transport: &'a SdoTransport,
}

impl<'a> FastSdo<'a> {
    pub(super) const fn new(transport: &'a SdoTransport) -> Self {
        Self { transport }
    }

    /// 通过快速 SDO 读取远程对象，并按指定类型解码。
    pub(crate) async fn read(
        &self,
        node: NodeId,
        address: Address,
        data_type: DataType,
    ) -> Result<Value, CanopenError> {
        let request = sdo::encode_upload_request(address);
        let response = self.exchange(node, address, &request).await?;
        sdo::decode_upload_expedited_response(&response, data_type)
            .map(|(_, value)| value)
            .map_err(CanopenError::Protocol)
    }

    /// 通过快速 SDO 写入远程对象，并等待设备确认。
    pub(crate) async fn write(
        &self,
        node: NodeId,
        address: Address,
        value: Value,
    ) -> Result<(), CanopenError> {
        let request =
            sdo::encode_download_expedited(address, &value).map_err(CanopenError::Protocol)?;
        let response = self.exchange(node, address, &request).await?;
        sdo::decode_download_response(&response)
            .map(|_| ())
            .map_err(CanopenError::Protocol)
    }

    async fn exchange(
        &self,
        node: NodeId,
        address: Address,
        request: &sdo::SdoPayload,
    ) -> Result<sdo::SdoPayload, CanopenError> {
        let mut session = self.transport.begin(node, address).await?;
        let response = session.exchange(request).await?;
        if let Ok((_, code)) = sdo::decode_abort(&response) {
            return Err(CanopenError::Abort(code));
        }
        Ok(response)
    }
}
