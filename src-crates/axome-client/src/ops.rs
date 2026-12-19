use crate::{RemoteClient, RemoteError};
use axome_protocol::rpc::{Reply, Request};

macro_rules! define_client_op {
    (#[route(connection)] Pair => $($row:tt)*) => {};
    (#[route($route:ident)] $variant:ident => $method:ident(
        $($arg:ident: $ty:ty),*
    ) -> $ret:ty;) => {
        pub async fn $method(&self, $($arg: $ty),*) -> Result<$ret, RemoteError> {
            self.call_as(None, &Request::$variant { $($arg),* }, Reply::$method).await
        }
    };
}

macro_rules! define_client_ops {
    ($(
        #[route($route:ident)] $variant:ident => $method:ident(
            $($arg:ident: $ty:ty),* $(,)?
        ) -> $ret:ty;
    )*) => {
        impl RemoteClient {
            $(define_client_op! {
                #[route($route)] $variant => $method($($arg: $ty),*) -> $ret;
            })*
        }
    };
}

axome_protocol::axome_rpc_ops!(define_client_ops);
