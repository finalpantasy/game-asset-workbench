using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text.Json;

namespace Gaw.Workbench;

internal static class Program
{
    internal static readonly string Settings = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "Game Asset Workbench", "Audio Studio");

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern int SetCurrentProcessExplicitAppUserModelID(string appId);

    [STAThread]
    private static int Main(string[] args)
    {
        var workspaces = new List<WorkspaceRequest>();
        string? check = null;
        try
        {
            for (int i = 0; i < args.Length; i += 2)
            {
                if (i + 1 >= args.Length)
                    throw new ArgumentException($"Provide a path after {args[i]}.");
                string path = Path.GetFullPath(args[i + 1]);
                switch (args[i])
                {
                    case "--project":
                    case "--audio": workspaces.Add(new(WorkspaceKind.Audio, path)); break;
                    case "--song": workspaces.Add(WorkspaceRequest.FromSong(path)); break;
                    case "--texture": workspaces.Add(new(WorkspaceKind.Texture, path)); break;
                    case "--model": workspaces.Add(new(WorkspaceKind.Model, path)); break;
                    case "--scene": workspaces.Add(new(WorkspaceKind.Scene, path)); break;
                    case "--smoke-test": check = path; break;
                    default: throw new ArgumentException("Use --audio, --song, --texture, --model, or --scene followed by a path.");
                }
            }
            if (check is not null)
            {
                if (workspaces.Count != 1 || workspaces[0].Kind != WorkspaceKind.Audio)
                    throw new ArgumentException("The smoke test requires a temporary project folder.");
                using var server = StudioServer.Start(workspaces[0].Path, CancellationToken.None).GetAwaiter().GetResult();
                using var http = new HttpClient { Timeout = TimeSpan.FromSeconds(15) };
                File.WriteAllText(check, http.GetStringAsync(new Uri(server.Address, "revisions")).GetAwaiter().GetResult());
                return 0;
            }
            SetCurrentProcessExplicitAppUserModelID("FinalPantasy.GAW.Workbench");
            ApplicationConfiguration.Initialize();
            Application.Run(new WorkbenchApp(workspaces));
            return 0;
        }
        catch (Exception error)
        {
            if (check is not null)
                File.WriteAllText(check, JsonSerializer.Serialize(new { error = error.Message }));
            else
                MessageBox.Show(error.Message, "Game Asset Workbench", MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
    }

    internal static string LastAudioProject()
    {
        string record = Path.Combine(Settings, "last-project.txt");
        try
        {
            string path = File.ReadAllText(record).Trim();
            if (Path.IsPathFullyQualified(path) && Directory.Exists(path))
                return path;
        }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
        return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments),
                            "Game Asset Workbench", "Audio");
    }

    internal static void RememberAudioProject(string folder)
    {
        try { File.WriteAllText(Path.Combine(Settings, "last-project.txt"), folder); }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
    }
}

internal sealed class StudioServer(Process process, Uri address) : IDisposable
{
    public Uri Address { get; } = address;

    public static async Task<StudioServer> Start(string project, CancellationToken closing)
    {
        string app = AppContext.BaseDirectory;
        string python = Path.Combine(app, "runtime", "python", "python.exe");
        string analysis = Path.Combine(Program.Settings, "analysis-python.txt");
        if (File.Exists(analysis))
        {
            string interpreter = File.ReadAllText(analysis).Trim();
            if (Path.IsPathFullyQualified(interpreter) && File.Exists(interpreter))
                python = interpreter;
        }
        string studio = Path.Combine(app, "tools", "audio_library.py");
        if (!File.Exists(python) || !File.Exists(studio))
            throw new FileNotFoundException("Extract the complete Windows download before opening GAW Audio Studio.");
        Directory.CreateDirectory(project);

        var config = new ProcessStartInfo(python)
        {
            WorkingDirectory = project, CreateNoWindow = true, UseShellExecute = false,
            RedirectStandardOutput = true, RedirectStandardError = true
        };
        foreach (string value in new[] { "-B", "-X", "utf8", studio, "serve", "--project-root", project,
            "--config", Path.Combine(project, "libraries.json"), "--catalog", Path.Combine(project, "catalog.json") })
            config.ArgumentList.Add(value);
        config.Environment["PYTHONNOUSERSITE"] = "1";
        config.Environment["PATH"] = Path.GetDirectoryName(python) + Path.PathSeparator + config.Environment["PATH"];
        string localConverter = Path.Combine(Program.Settings, "projectconverter");
        if (File.Exists(Path.Combine(localConverter, "gaw-projectconverter.json")))
            config.Environment["GAW_PROJECTCONVERTER_LIB"] = localConverter;
        string ffmpeg = Path.Combine(Program.Settings, "ffmpeg-folder.txt");
        if (File.Exists(ffmpeg))
        {
            string path = File.ReadAllText(ffmpeg).Trim();
            if (Path.IsPathFullyQualified(path) && File.Exists(Path.Combine(path, "ffmpeg.exe")))
                config.Environment["PATH"] = path + Path.PathSeparator + config.Environment["PATH"];
        }

        Process child = Process.Start(config) ?? throw new InvalidOperationException("Could not start the audio service.");
        try
        {
            child.PriorityClass = ProcessPriorityClass.BelowNormal;
            Task<string> failure = child.StandardError.ReadToEndAsync();
            string? line = await child.StandardOutput.ReadLineAsync(closing).AsTask()
                .WaitAsync(TimeSpan.FromSeconds(40), closing).ConfigureAwait(false);
            if (line is null)
                throw new InvalidOperationException((await failure.WaitAsync(TimeSpan.FromSeconds(2)).ConfigureAwait(false)).Trim());
            if (!Uri.TryCreate(line, UriKind.Absolute, out Uri? url) || url.Scheme != "http" ||
                url.Host != "127.0.0.1" || url.AbsolutePath.Length < 25 || !url.AbsolutePath.EndsWith('/'))
                throw new InvalidOperationException("The audio service returned an invalid address.");
            return new StudioServer(child, url);
        }
        catch
        {
            Stop(child);
            throw;
        }
    }

    internal static void Stop(Process child)
    {
        using (child)
        {
            try
            {
                if (!child.HasExited)
                {
                    child.Kill(entireProcessTree: true);
                    child.WaitForExit(5000);
                }
            }
            catch (InvalidOperationException) { }
        }
    }

    public void Dispose() => Stop(process);
}
