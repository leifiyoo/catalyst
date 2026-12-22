package dev.catalyst.analytics.collector;

public class TpsCollectorTest {
    public static void run() {
        if (TpsCollector.readMspt(new PaperServer()).orElseThrow() != 1.24) {
            throw new AssertionError("Expected Paper's measured tick time.");
        }
        if (TpsCollector.readMspt(new Object()).isPresent()) {
            throw new AssertionError("Expected no tick time without the Paper API.");
        }
    }

    public static class PaperServer {
        public double getAverageTickTime() {
            return 1.236;
        }
    }
}
