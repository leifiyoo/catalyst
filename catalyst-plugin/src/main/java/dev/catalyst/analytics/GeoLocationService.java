package dev.catalyst.analytics;

import com.google.gson.Gson;
import dev.catalyst.analytics.data.DataManager;
import org.bukkit.Bukkit;

import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.InetAddress;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.time.Instant;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;

/**
 * Async IP geolocation service through the endpoint in config.yml.
 * Includes rate limiting and caching.
 */
public class GeoLocationService {

    /** An answer is about 1 KB. */
    private static final int MAX_RESPONSE_BYTES = 64 * 1024;

    private final CatalystAnalyticsPlugin plugin;
    private final Gson gson = new Gson();
    private final RateLimiter limiter = new RateLimiter();
    /** The players waiting for a running lookup, by address. */
    private final Map<String, Set<String>> waiting = new HashMap<>();

    public GeoLocationService(CatalystAnalyticsPlugin plugin) {
        this.plugin = plugin;
    }

    /**
     * Look up geolocation for an IP address asynchronously.
     * Results are cached and applied to the player's data.
     */
    public void lookupAsync(String playerUuid, String ipAddress) {
        if (!isPublicAddress(ipAddress)) {
            return;
        }

        // Check cache first
        DataManager dm = plugin.getDataManager();
        DataManager.GeoData cached = dm.getCachedGeo(ipAddress);
        int cacheDuration = plugin.getConfig().getInt("geolocation.cache-minutes", 1440);
        if (cached != null && (Instant.now().getEpochSecond() - cached.cachedAt) < cacheDuration * 60L) {
            dm.setPlayerGeo(playerUuid, cached);
            return;
        }

        // Players behind one address share a lookup.
        synchronized (waiting) {
            Set<String> players = waiting.get(ipAddress);
            if (players != null) {
                players.add(playerUuid);
                return;
            }
            waiting.put(ipAddress, new HashSet<>(Set.of(playerUuid)));
        }

        // Run HTTP request async
        Bukkit.getScheduler().runTaskAsynchronously(plugin, () -> {
            DataManager.GeoData geo = null;
            try {
                int rateLimit = plugin.getConfig().getInt("geolocation.rate-limit", 30);
                if (limiter.allow(System.nanoTime(), rateLimit)) {
                    geo = request(ipAddress);
                }
            } catch (Exception e) {
                // The message may hold the request URL, and with it the player's address.
                plugin.getLogger().fine("Geo lookup failed: " + e.getClass().getSimpleName());
            } finally {
                Set<String> players;
                synchronized (waiting) {
                    // Cached first, so that a player who joins right now finds the answer.
                    if (geo != null) dm.cacheGeo(ipAddress, geo);
                    players = waiting.remove(ipAddress);
                }
                if (geo != null) {
                    for (String uuid : players) dm.setPlayerGeo(uuid, geo);
                }
            }
        });
    }

    private DataManager.GeoData request(String ipAddress) throws IOException {
        String apiUrl = plugin.getConfig().getString("geolocation.api-url", "https://ipapi.co/{ip}/json/");
        HttpURLConnection conn = (HttpURLConnection) new URL(apiUrl.replace("{ip}", ipAddress)).openConnection();
        try {
            conn.setRequestMethod("GET");
            conn.setConnectTimeout(5000);
            conn.setReadTimeout(5000);
            conn.setRequestProperty("User-Agent", "CatalystAnalytics/1.0");
            if (conn.getResponseCode() != 200) return null;

            byte[] body;
            try (InputStream input = conn.getInputStream()) {
                body = input.readNBytes(MAX_RESPONSE_BYTES);
            }
            DataManager.GeoData geo =
                    gson.fromJson(new String(body, StandardCharsets.UTF_8), DataManager.GeoData.class);
            if (geo == null || !geo.isSuccessful()) return null;
            geo.normalizeProviderFields();
            geo.cachedAt = Instant.now().getEpochSecond();
            return geo;
        } finally {
            conn.disconnect();
        }
    }

    /** Allows a number of requests per minute, also when several lookups ask at once. */
    public static class RateLimiter {
        private static final long MINUTE = 60_000_000_000L;

        private long started;
        private int requests;

        public synchronized boolean allow(long now, int limit) {
            if (requests == 0 || now - started >= MINUTE) {
                started = now;
                requests = 0;
            }
            if (requests >= limit) return false;
            requests++;
            return true;
        }
    }

    private boolean isPublicAddress(String ipAddress) {
        if (ipAddress == null || ipAddress.isEmpty()) {
            return false;
        }

        try {
            InetAddress address = InetAddress.getByName(ipAddress);
            if (
                    address.isAnyLocalAddress() ||
                    address.isLoopbackAddress() ||
                    address.isLinkLocalAddress() ||
                    address.isSiteLocalAddress() ||
                    address.isMulticastAddress()
            ) {
                return false;
            }

            String normalized = address.getHostAddress().toLowerCase();
            return !(normalized.startsWith("fc") || normalized.startsWith("fd"));
        } catch (Exception ignored) {
            return false;
        }
    }
}
