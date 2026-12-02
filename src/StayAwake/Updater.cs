using System.Diagnostics;
using System.Reflection;
using System.Security.Cryptography;

namespace StayAwake;

/// <summary>
/// Finds a newer release on GitHub and installs it. Uses the plain releases page rather than
/// GitHub's API, which allows only 60 requests an hour per network.
/// </summary>
static class Updater
{
    const string Repo = "https://github.com/TimWJT/stay-awake";
    const long MaxInstallerBytes = 200L * 1024 * 1024;

    public static Version Current { get; } = Trim(Assembly.GetExecutingAssembly().GetName().Version ?? new Version(0, 0, 0));

    /// <summary>The public half of the key releases are signed with (P-256 X and Y as hex), or null in a build without one.</summary>
    static readonly string? PublicKey = ReadKey();

    public static bool CanInstall => PublicKey is not null;

    /// <summary>The newest published version, or null if there is no release yet.</summary>
    public static async Task<Version?> LatestAsync()
    {
        using var http = Client(followRedirects: false, TimeSpan.FromSeconds(20));
        using var response = await http.GetAsync($"{Repo}/releases/latest");
        // releases/latest redirects to releases/tag/v1.2.3, or to the releases list when there are none.
        return ParseTag(response.Headers.Location?.ToString());
    }

    public static Version? ParseTag(string? location)
    {
        const string marker = "/releases/tag/v";
        var at = location?.IndexOf(marker, StringComparison.Ordinal) ?? -1;
        if (at < 0) return null;
        return Version.TryParse(location![(at + marker.Length)..], out var v) ? Trim(v) : null;
    }

    public static bool IsNewer(Version latest) => latest > Current;

    /// <summary>Downloads the installer, checks its signature and returns its path.</summary>
    public static async Task<string> DownloadAsync(Version version)
    {
        if (PublicKey is null) throw new InvalidOperationException("This copy can't install updates. Download the new version from GitHub.");
        var name = $"StayAwake-{version}-setup.exe";
        using var http = Client(followRedirects: true, TimeSpan.FromMinutes(5));
        var url = $"{Repo}/releases/download/v{version}/{name}";
        var signature = (await http.GetStringAsync(url + ".sig")).Trim();
        var bytes = await ReadCapped(http, url);
        if (!Verify(bytes, signature, PublicKey))
            throw new InvalidDataException("The update's signature doesn't match, so it was not installed.");

        var folder = Path.Combine(Path.GetTempPath(), "StayAwake-update");
        Directory.CreateDirectory(folder);
        var path = Path.Combine(folder, name);
        await File.WriteAllBytesAsync(path, bytes);
        return path;
    }

    /// <summary>Deletes installers left from earlier updates (not one that may still be running).</summary>
    public static void CleanUp()
    {
        var folder = Path.Combine(Path.GetTempPath(), "StayAwake-update");
        if (!Directory.Exists(folder)) return;
        foreach (var file in Directory.GetFiles(folder))
        {
            try { if (DateTime.UtcNow - File.GetLastWriteTimeUtc(file) > TimeSpan.FromMinutes(5)) File.Delete(file); }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
        }
    }

    /// <summary>Starts the installer silently. It waits for this app to close, then starts the new version.</summary>
    public static void RunInstaller(string path) =>
        Process.Start(new ProcessStartInfo(path, ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"]) { UseShellExecute = false });

    /// <summary>Checks an ECDSA P-256 signature (r and s, as hex) of the file's SHA-256.</summary>
    public static bool Verify(byte[] file, string signatureHex, string publicKeyHex)
    {
        try
        {
            var key = Convert.FromHexString(publicKeyHex.Trim());
            var signature = Convert.FromHexString(signatureHex.Trim());
            if (key.Length != 64 || signature.Length != 64) return false;
            using var ec = ECDsa.Create(new ECParameters
            {
                Curve = ECCurve.NamedCurves.nistP256,
                Q = new ECPoint { X = key[..32], Y = key[32..] }
            });
            return ec.VerifyHash(SHA256.HashData(file), signature);
        }
        catch (FormatException) { return false; }
        catch (CryptographicException) { return false; }
    }

    static HttpClient Client(bool followRedirects, TimeSpan timeout)
    {
        var http = new HttpClient(new HttpClientHandler { AllowAutoRedirect = followRedirects }) { Timeout = timeout };
        http.DefaultRequestHeaders.UserAgent.ParseAdd($"StayAwake/{Current}");
        return http;
    }

    static async Task<byte[]> ReadCapped(HttpClient http, string url)
    {
        using var response = await http.GetAsync(url, HttpCompletionOption.ResponseHeadersRead);
        response.EnsureSuccessStatusCode();
        await using var stream = await response.Content.ReadAsStreamAsync();
        using var buffer = new MemoryStream();
        var chunk = new byte[81920];
        int read;
        while ((read = await stream.ReadAsync(chunk)) > 0)
        {
            buffer.Write(chunk, 0, read);
            if (buffer.Length > MaxInstallerBytes) throw new InvalidDataException("The download is far bigger than the installer should be, so it was stopped.");
        }
        return buffer.ToArray();
    }

    static string? ReadKey()
    {
        using var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream("update-key.pub");
        if (stream is null) return null;
        using var reader = new StreamReader(stream);
        return reader.ReadToEnd().Trim();
    }

    static Version Trim(Version v) => new(v.Major, v.Minor, Math.Max(v.Build, 0));
}
