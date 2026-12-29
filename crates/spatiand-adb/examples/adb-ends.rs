//! `adb-ends <pairing address> <code> <connection address> <key.pem>`: pairs with an adbd, or the
//! stand-in for one (tools/stand-in-adbd.c), connects to it and runs a command. tools/old-and-new.py
//! runs this tree's and an older one's.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let key = spatiand_adb::AdbKey::from_pem(&std::fs::read_to_string(&args[3]).expect("a key")).expect("adb's key");
    let guid = spatiand_adb::pair(args[0].parse().unwrap(), &args[1], &key, "spatiand@test").unwrap_or_else(|e| panic!("{e}"));
    println!("paired with {guid}");
    let mut adb = spatiand_adb::Connection::connect(args[2].parse().unwrap(), &key).expect("connected");
    println!("connected to {}", adb.banner);
    println!("it said: {}", String::from_utf8_lossy(&adb.exec("echo hello").expect("run")));
}
