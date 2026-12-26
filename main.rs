use tonic::{transport::Server, Request, Response, Status};
use proto::native_network::native_network_server::NativeNetwork;
use proto::native_network::empty::Empty;

mod proto {
    tonic::include_proto!("native_network");
}

#[derive(Default)]
struct NativeNetworkServer;

#[tonic::async_trait]
impl NativeNetwork for NativeNetworkServer {
    async fn send_message(
        &self,
        request: Request<Empty>,
    ) -> Result<Response<Empty>, Status> {
        let request = request.into_inner();
        // Handle message
        Ok(Response::new(Empty {}))
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let addr = "0.0.0.0:50051".parse()?;
    let native_network = NativeNetworkServer::default();

    Server::builder()
        .add_service(NativeNetworkServer::service(native_network))
        .serve(addr)
        .await?;

    Ok(())
}
