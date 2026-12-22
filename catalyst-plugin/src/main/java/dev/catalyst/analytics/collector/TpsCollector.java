package dev.catalyst.analytics.collector;

import dev.catalyst.analytics.CatalystAnalyticsPlugin;
import org.bukkit.Bukkit;

import java.util.OptionalDouble;

/**
 * Samples TPS (ticks per second) and MSPT (milliseconds per tick) at configurable intervals.
 * Counts ticks for TPS and uses Paper's measured tick time for MSPT when available.
 */
public class TpsCollector {

    private final CatalystAnalyticsPlugin plugin;
    private long lastPollTime;

    public TpsCollector(CatalystAnalyticsPlugin plugin) {
        this.plugin = plugin;
    }

    public void start() {
        int intervalSeconds = plugin.getConfig().getInt("collection.tps-interval", 60);
        long intervalTicks = intervalSeconds * 20L;

        // Initialize baseline
        lastPollTime = System.nanoTime();

        Bukkit.getScheduler().runTaskTimer(plugin, () -> {
            long now = System.nanoTime();
            long elapsed = now - lastPollTime;
            double seconds = elapsed / 1_000_000_000.0;
            double tps = intervalTicks / seconds;
            tps = Math.min(tps, 20.0);
            tps = Math.round(tps * 100.0) / 100.0;

            plugin.getDataManager().addTpsSample(tps);
            readMspt(Bukkit.getServer()).ifPresent(plugin.getDataManager()::addMsptSample);
            lastPollTime = now;
        }, intervalTicks, intervalTicks);
    }

    static OptionalDouble readMspt(Object server) {
        try {
            Object value = server.getClass().getMethod("getAverageTickTime").invoke(server);
            if (value instanceof Double mspt && Double.isFinite(mspt) && mspt >= 0) {
                return OptionalDouble.of(Math.round(mspt * 100.0) / 100.0);
            }
        } catch (ReflectiveOperationException ignored) {
            return OptionalDouble.empty();
        }
        return OptionalDouble.empty();
    }
}
