//! SPAKE2, which adb's pairing runs: BoringSSL's own, as the phone's adbd has it. No other library
//! has it with BoringSSL's points and its transcript, and any difference anywhere has adbd derive
//! another key, and pairing fail with no word as to why.

#[cfg(test)]
mod written_out;

/// Which side: adb's client is alice, adbd bob.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Alice,
    #[cfg_attr(not(test), allow(dead_code))]
    Bob,
}

/// One side's half of the exchange, from its message to the shared key.
pub struct Spake2 {
    context: *mut bssl_sys::SPAKE2_CTX,
    my_msg: [u8; 32],
}

impl Spake2 {
    /// Start one side; names are compared byte for byte, NUL and all where adb has one.
    pub fn new(role: Role, my_name: &[u8], their_name: &[u8], password: &[u8]) -> Spake2 {
        let role = match role {
            Role::Alice => bssl_sys::spake2_role_t_spake2_role_alice,
            Role::Bob => bssl_sys::spake2_role_t_spake2_role_bob,
        };
        // SAFETY: each pointer goes with the length of what it points to; the context is checked,
        // and is freed once, by `drop`.
        unsafe {
            let context = bssl_sys::SPAKE2_CTX_new(role, my_name.as_ptr(), my_name.len(), their_name.as_ptr(), their_name.len());
            assert!(!context.is_null(), "no memory for SPAKE2");
            let mut spake = Spake2 { context, my_msg: [0; 32] };
            let (to, room, mut length) = (spake.my_msg.as_mut_ptr(), spake.my_msg.len(), 0);
            let done = bssl_sys::SPAKE2_generate_msg(context, to, &mut length, room, password.as_ptr(), password.len());
            assert!(done == 1 && length == room, "SPAKE2 gave no message");
            spake
        }
    }

    /// What to send the other side.
    pub fn message(&self) -> [u8; 32] {
        self.my_msg
    }

    /// The shared key, from the other side's message; `None` if it is not a point on the curve.
    /// Once: the exchange is over with it.
    pub fn finish(&mut self, their_msg: &[u8]) -> Option<[u8; 64]> {
        let mut key = [0u8; 64];
        let mut length = 0;
        // SAFETY: as in `new`; asked a second time it answers with an error.
        let done = unsafe { bssl_sys::SPAKE2_process_msg(self.context, key.as_mut_ptr(), &mut length, key.len(), their_msg.as_ptr(), their_msg.len()) };
        (done == 1 && length == key.len()).then_some(key)
    }
}

impl Drop for Spake2 {
    fn drop(&mut self) {
        // SAFETY: made in `new`, freed here alone.
        unsafe { bssl_sys::SPAKE2_CTX_free(self.context) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIENT: &[u8] = b"adb pair client\0";
    const SERVER: &[u8] = b"adb pair server\0";

    #[test]
    fn both_sides_agree_and_a_wrong_password_does_not() {
        for (theirs, same) in [(b"123456", true), (b"654321", false)] {
            let mut alice = Spake2::new(Role::Alice, CLIENT, SERVER, b"123456");
            let mut bob = Spake2::new(Role::Bob, SERVER, CLIENT, theirs);
            let (to_bob, to_alice) = (alice.message(), bob.message());
            assert_eq!(alice.finish(&to_alice).unwrap() == bob.finish(&to_bob).unwrap(), same);
        }
    }

    /// Against the exchange written out, in both roles: that one is pinned to what the released
    /// programs send, byte for byte (`written_out`).
    #[test]
    fn it_is_the_exchange_that_was_written_out() {
        for (mine, theirs) in [(Role::Alice, Role::Bob), (Role::Bob, Role::Alice)] {
            let (my_name, their_name) = if mine == Role::Alice { (CLIENT, SERVER) } else { (SERVER, CLIENT) };
            let mut me = Spake2::new(mine, my_name, their_name, b"482915 and 64 bytes");
            let them = written_out::Spake2::new(theirs, their_name, my_name, b"482915 and 64 bytes", &spatiand_tls::crypto::rand_array());
            assert_eq!(me.finish(&them.message()), them.finish(&me.message()), "as {mine:?}");
        }
    }

    /// What a phone could send that is no message: the wrong length, or no point at all (y = 2 is
    /// not on the curve).
    #[test]
    fn what_is_no_message_gives_no_key() {
        let mut not_a_point = [0u8; 32];
        not_a_point[0] = 2;
        for wrong in [&[1u8; 31][..], &not_a_point[..], &[]] {
            assert!(Spake2::new(Role::Alice, CLIENT, SERVER, b"123456").finish(wrong).is_none());
        }
    }
}
