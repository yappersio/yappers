mod friend_packet;
mod friend_request;

pub use friend_packet::{FriendPacketHandlerV2, FriendPacketServiceError, FriendPacketServiceV2};
pub use friend_request::{
    FriendControlBodyV2, FriendRequestHandlerV2, FriendRequestServiceError, FriendRequestServiceV2,
};
