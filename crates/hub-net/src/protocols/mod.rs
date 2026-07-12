mod friend_packet;
mod friend_request;

pub use friend_packet::{
    FriendPacketClientError, FriendPacketClientV2, FriendPacketHandlerV2, FriendPacketServiceError,
    FriendPacketServiceV2,
};
pub use friend_request::{
    FriendControlBodyV2, FriendRequestClientError, FriendRequestClientV2, FriendRequestHandlerV2,
    FriendRequestServiceError, FriendRequestServiceV2,
};
