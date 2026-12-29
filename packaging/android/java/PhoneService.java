package com.kobaproduction.remote;

import java.net.Inet4Address;
import java.net.InetAddress;
import java.util.Collection;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

/** Only LAN endpoints with the expected protocol and service role are eligible. */
final class PhoneService {
    private PhoneService() {}

    static final class Computer {
        final String name, ip, auth, id, hint;
        Computer(String name, String ip, String auth, String id, String hint) {
            this.name = name;
            this.ip = ip;
            this.auth = auth;
            this.id = id;
            this.hint = hint;
        }
        boolean trusted() { return "trusted".equals(auth); }
        boolean nearby() { return "nearby".equals(auth); }
    }

    // One listing, two independent endpoints. Presence says nothing about authorization.
    static final class Listing {
        Computer pairing;
        Computer resume;

        boolean pairingOnly() { return resume == null && pairing != null; }
    }

    static Map<String, Listing> visible(Collection<Computer> services, Set<String> saved) {
        Map<String, Listing> result = new LinkedHashMap<>();
        for (Computer pc : services) {
            if (pc.trusted() && !saved.contains(pc.id)) continue;
            Listing item = result.computeIfAbsent(pc.id, ignored -> new Listing());
            if (pc.trusted()) item.resume = pc;
            else item.pairing = pc;
        }
        return result;
    }

    static String selected(Collection<Computer> services, String token) {
        if (token == null) return null;
        String id = null;
        for (Computer pc : services) {
            if (!matchesTag(pc.hint, token)) continue;
            if (id != null && !id.equals(pc.id)) return null;
            id = pc.id;
        }
        return id;
    }

    static boolean accepts(String version, int port, String auth, String id) {
        if (!"2".equals(version) || !id.matches("[0-9a-f]{64}")) return false;
        if ("trusted".equals(auth)) return port == 9174;
        return port == 9173 && ("code".equals(auth) || "password".equals(auth)
            || "nearby".equals(auth));
    }

    static String localAddress(List<InetAddress> addresses) {
        for (InetAddress address : addresses) {
            if (address instanceof Inet4Address && address.isSiteLocalAddress())
                return address.getHostAddress();
        }
        return null;
    }

    static boolean matchesTag(String hint, String token) {
        return token != null && token.matches("nfc:[0-9a-f]{64}")
            && token.substring(4, 20).equals(hint);
    }
}
