#![cfg(feature = "manual-tests")]

use heronite_minecraft::servers::ping;

#[test]
fn public_server_list_ping_is_reachable_when_network_allows() {
    let status = ping("mc.hypixel.net");
    if status.online {
        assert!(!status.version_name.is_empty() || status.players_max > 0);
        eprintln!("hypixel: {} players {} / {}", status.version_name, status.players_online, status.players_max);
    } else {
        eprintln!("mc.hypixel.net could not be reached from this network: {}", status.error);
    }
}
