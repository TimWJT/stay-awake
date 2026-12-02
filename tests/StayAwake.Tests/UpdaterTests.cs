using System.Security.Cryptography;
using StayAwake;
using Xunit;

public sealed class UpdaterTests
{
    [Theory]
    [InlineData("https://github.com/TimWJT/stay-awake/releases/tag/v1.2.3", "1.2.3")]
    [InlineData("https://github.com/TimWJT/stay-awake/releases/tag/v2.0", "2.0.0")]
    [InlineData("https://github.com/TimWJT/stay-awake/releases", null)]
    [InlineData("https://github.com/TimWJT/stay-awake/releases/tag/vnope", null)]
    [InlineData(null, null)]
    public void Reads_the_version_from_the_latest_release_link(string? location, string? expected) =>
        Assert.Equal(expected, Updater.ParseTag(location)?.ToString());

    [Fact]
    public void Only_a_higher_version_is_an_update()
    {
        Assert.True(Updater.IsNewer(new Version(Updater.Current.Major + 1, 0, 0)));
        Assert.False(Updater.IsNewer(Updater.Current));
        Assert.False(Updater.IsNewer(new Version(0, 0, 1)));
    }

    // Signed the same way tools/sign-release.ps1 does it: ECDSA P-256 over the file's SHA-256.
    static (string publicKey, string signature) Sign(byte[] file)
    {
        using var ec = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        var q = ec.ExportParameters(false).Q;
        return (Convert.ToHexString([.. q.X!, .. q.Y!]), Convert.ToHexString(ec.SignHash(SHA256.HashData(file))));
    }

    [Fact]
    public void Accepts_a_correctly_signed_installer()
    {
        var file = "installer bytes"u8.ToArray();
        var (key, sig) = Sign(file);
        Assert.True(Updater.Verify(file, sig.ToLowerInvariant(), key.ToLowerInvariant()));
    }

    [Fact]
    public void Refuses_a_changed_installer_or_another_key()
    {
        var file = "installer bytes"u8.ToArray();
        var (key, sig) = Sign(file);
        var (otherKey, _) = Sign(file);
        Assert.False(Updater.Verify("installer bytez"u8.ToArray(), sig, key));
        Assert.False(Updater.Verify(file, sig, otherKey));
        Assert.False(Updater.Verify(file, "not hex", key));
        Assert.False(Updater.Verify(file, sig[..10], key));
    }
}
