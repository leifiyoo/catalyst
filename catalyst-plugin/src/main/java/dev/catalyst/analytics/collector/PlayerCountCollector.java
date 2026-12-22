package dev.catalyst.analytics.collector;

import dev.catalyst.analytics.CatalystAnalyticsPlugin;
import org.bukkit.Bukkit;

/**
 * Takes periodic snapshots of the online player count.
 */
public class PlayerCountCollector {

    private final CatalystAnalyticsPlugin plugin;

    public PlayerCountCollector(CatalystAnalyticsPlugin plugin) {
        this.plugin = plugin;
    }

    public void start() {
        long intervalTicks = CatalystAnalyticsPlugin.intervalTicks(plugin.getConfig(), "collection.player-count-interval", 300);

        // Must read player count on main thread, then store async-safe
        Bukkit.getScheduler().runTaskTimer(plugin, () -> {
            int count = Bukkit.getOnlinePlayers().size();
            plugin.getDataManager().addPlayerCountSnapshot(count);
        }, intervalTicks, intervalTicks);
    }
}
