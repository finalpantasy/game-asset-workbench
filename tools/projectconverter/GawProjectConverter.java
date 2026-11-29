import java.io.File;
import java.util.ArrayList;
import java.util.List;

import de.mossgrabers.projectconverter.INotifier;
import de.mossgrabers.projectconverter.core.IDestinationFormat;
import de.mossgrabers.projectconverter.core.ISourceFormat;
import de.mossgrabers.projectconverter.format.dawproject.DawProjectCreator;
import de.mossgrabers.projectconverter.format.dawproject.DawProjectDetector;
import de.mossgrabers.projectconverter.format.reaper.ReaperCreator;
import de.mossgrabers.projectconverter.format.reaper.ReaperDetector;

/** Console entry point for the separately built ProjectConverter 1.2.14 library. */
public final class GawProjectConverter implements INotifier {
    private final List<String> errors = new ArrayList<>();

    @Override
    public void log(String id, String... details) {}

    @Override
    public void logError(String id, String... details) {
        errors.add(id + " " + String.join(" ", details));
    }

    @Override
    public void logError(String id, Throwable error) {
        logError(id, error.toString());
    }

    @Override
    public void logError(Throwable error) {
        errors.add(error.toString());
    }

    @Override
    public void updateButtonStates(boolean canClose) {}

    @Override
    public boolean isCancelled() {
        return false;
    }

    public static void main(String[] args) throws Exception {
        if (args.length != 3 || !(args[0].equals("to-reaper") || args[0].equals("from-reaper"))) {
            throw new IllegalArgumentException("Use to-reaper or from-reaper, a source file, and an output directory");
        }
        boolean toReaper = args[0].equals("to-reaper");
        var notifier = new GawProjectConverter();
        ISourceFormat reader = toReaper ? new DawProjectDetector(notifier) : new ReaperDetector(notifier);
        IDestinationFormat writer = toReaper ? new ReaperCreator(notifier) : new DawProjectCreator(notifier);
        try (var project = reader.read(new File(args[1]))) {
            writer.write(project, new File(args[2]));
        }
        for (String error : notifier.errors) {
            System.out.println(error);
        }
    }
}
