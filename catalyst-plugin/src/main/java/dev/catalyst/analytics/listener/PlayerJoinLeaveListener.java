package dev.catalyst.analytics.listener;

import dev.catalyst.analytics.CatalystAnalyticsPlugin;
import dev.catalyst.analytics.data.DataManager;
import org.bukkit.Bukkit;
import org.bukkit.entity.Player;
import org.bukkit.event.EventHandler;
import org.bukkit.event.EventPriority;
import org.bukkit.event.Listener;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerQuitEvent;

import java.net.InetSocketAddress;
import java.util.UUID;

/** Tracks joins and leaves, and records the client details exposed by the server. */
public class PlayerJoinLeaveListener implements Listener {
    private final CatalystAnalyticsPlugin plugin;

    public PlayerJoinLeaveListener(CatalystAnalyticsPlugin plugin) {
        this.plugin = plugin;
    }

    @EventHandler(priority = EventPriority.MONITOR, ignoreCancelled = true)
    public void onJoin(PlayerJoinEvent event) {
        Player player = event.getPlayer();
        UUID playerId = player.getUniqueId();
        String uuid = playerId.toString();
        DataManager dm = plugin.getDataManager();
        dm.recordJoin(uuid, player.getName());

        if (plugin.isTrackingEnabled("track-player-versions", "stats.client-version")) {
            Bukkit.getScheduler().runTaskLater(plugin, () -> {
                if (!player.isOnline()) return;
                String version = viaVersion(playerId);
                if (version == null) version = serverVersion();
                if (version != null) dm.setPlayerClientVersionString(uuid, version);
            }, 20L);
        }

        if (plugin.isTrackingEnabled("track-player-clients", "stats.client-os")) {
            Bukkit.getScheduler().runTaskLater(plugin, () -> {
                try {
                    String brand = (String) player.getClass().getMethod("getClientBrandName").invoke(player);
                    if (brand != null && !brand.isEmpty()) {
                        dm.setPlayerClientBrand(uuid, ClientBrandListener.normalizeBrand(brand));
                    }
                } catch (ReflectiveOperationException ignored) {
                    // Not exposed by every Bukkit implementation.
                }
            }, 40L);
        }

        if (plugin.isTrackingEnabled("track-geolocation", "stats.geolocation")) {
            InetSocketAddress addr = player.getAddress();
            if (addr != null && addr.getAddress() != null) {
                plugin.getGeoLocationService().lookupAsync(uuid, addr.getAddress().getHostAddress());
            }
        }
    }

    @EventHandler(priority = EventPriority.MONITOR)
    public void onQuit(PlayerQuitEvent event) {
        String uuid = event.getPlayer().getUniqueId().toString();
        plugin.getDataManager().recordLeave(uuid);
    }

    private static String viaVersion(UUID playerId) {
        if (!Bukkit.getPluginManager().isPluginEnabled("ViaVersion")) return null;
        try {
            Class<?> via = Class.forName("com.viaversion.viaversion.api.Via");
            Class<?> apiType = Class.forName("com.viaversion.viaversion.api.ViaAPI");
            Class<?> protocolType = Class.forName("com.viaversion.viaversion.api.protocol.version.ProtocolVersion");
            Object api = via.getMethod("getAPI").invoke(null);
            Object protocol;
            try {
                protocol = apiType.getMethod("getPlayerProtocolVersion", UUID.class).invoke(api, playerId);
            } catch (NoSuchMethodException legacy) {
                int id = (int) apiType.getMethod("getPlayerVersion", UUID.class).invoke(api, playerId);
                protocol = protocolType.getMethod("getProtocol", int.class).invoke(null, id);
            }
            if (protocol != null && Boolean.TRUE.equals(protocolType.getMethod("isKnown").invoke(protocol))) {
                return (String) protocolType.getMethod("getName").invoke(protocol);
            }
        } catch (ReflectiveOperationException | LinkageError ignored) {
            // ViaVersion is optional; the server version is the fallback.
        }
        return null;
    }

    private static String serverVersion() {
        try {
            String version = (String) Bukkit.class.getMethod("getMinecraftVersion").invoke(null);
            if (version != null && !version.isEmpty()) return version;
        } catch (ReflectiveOperationException ignored) {
            // Older Bukkit exports the Minecraft version in its server description.
        }
        String server = Bukkit.getVersion();
        int start = server.indexOf("MC: ");
        if (start < 0) return null;
        int end = server.indexOf(')', start);
        return end < 0 ? null : server.substring(start + 4, end).trim();
    }
}
