using System.Runtime.InteropServices;
using System.Security;
using System.Security.Cryptography;
using System.Text;

namespace WinFall.WindowsShell;

/// <summary>
/// Controls whether a credential is retained by Windows Credential Manager for
/// the current logon session or persisted for the current Windows user.
/// </summary>
public enum CredentialPersistenceMode : uint
{
    SessionOnly = 1,
    Persistent = 2,
}

/// <summary>
/// Provides an explicit, opt-in boundary for credentials. Secrets are handed
/// to Windows Credential Manager, which stores them outside settings.json and
/// history.json using the current user's Windows-protected credential store.
///
/// No current shell UI invokes this class. Callers must explicitly choose a
/// persistence mode and call TrySave; otherwise a credential remains
/// session-only in the caller's memory. Methods fail closed on non-Windows
/// platforms, invalid input, unavailable Credential Manager APIs, or any
/// native failure. Diagnostics never contain targets, usernames, or secrets.
/// </summary>
public sealed class ShellCredentialStore
{
    private const uint GenericCredentialType = 1;
    private const int MaximumCredentialBytes = 5_120;

    /// <summary>
    /// Saves a credential in the current user's Windows Credential Manager.
    /// The caller explicitly selects session-only or persistent retention.
    /// </summary>
    public bool TrySave(
        string target,
        string secret,
        CredentialPersistenceMode persistence,
        out string diagnostic)
    {
        diagnostic = "Credential was not saved.";
        if (!OperatingSystem.IsWindows()
            || !TryValidateInput(target, secret, persistence, out var credentialBytes))
        {
            return false;
        }

        IntPtr targetPointer = IntPtr.Zero;
        IntPtr blobPointer = IntPtr.Zero;
        IntPtr usernamePointer = IntPtr.Zero;
        try
        {
            targetPointer = Marshal.StringToCoTaskMemUni(target);
            blobPointer = Marshal.AllocCoTaskMem(credentialBytes.Length);
            Marshal.Copy(credentialBytes, 0, blobPointer, credentialBytes.Length);
            usernamePointer = Marshal.StringToCoTaskMemUni(Environment.UserName);

            var nativeCredential = new NativeCredential
            {
                Type = GenericCredentialType,
                TargetName = targetPointer,
                CredentialBlobSize = (uint)credentialBytes.Length,
                CredentialBlob = blobPointer,
                Persist = (uint)persistence,
                UserName = usernamePointer,
            };

            if (!CredWrite(ref nativeCredential, 0))
            {
                return false;
            }

            diagnostic = persistence is CredentialPersistenceMode.Persistent
                ? "Credential saved by Windows Credential Manager."
                : "Credential saved for the current Windows session only.";
            return true;
        }
        catch (Exception ex) when (IsCredentialFailure(ex))
        {
            return false;
        }
        finally
        {
            CryptographicOperations.ZeroMemory(credentialBytes);
            if (blobPointer != IntPtr.Zero)
            {
                ZeroAndFree(blobPointer, credentialBytes.Length);
            }

            if (targetPointer != IntPtr.Zero)
            {
                Marshal.FreeCoTaskMem(targetPointer);
            }

            if (usernamePointer != IntPtr.Zero)
            {
                Marshal.FreeCoTaskMem(usernamePointer);
            }
        }
    }

    /// <summary>
    /// Reads a credential from the current user's Windows Credential Manager.
    /// The returned secret is owned by the caller and is never logged here.
    /// </summary>
    public bool TryRead(string target, out string? secret, out string diagnostic)
    {
        secret = null;
        diagnostic = "Credential was not read.";
        if (!OperatingSystem.IsWindows() || !TryValidateTarget(target))
        {
            return false;
        }

        IntPtr credentialPointer = IntPtr.Zero;
        try
        {
            if (!CredRead(target, GenericCredentialType, 0, out credentialPointer)
                || credentialPointer == IntPtr.Zero)
            {
                return false;
            }

            var nativeCredential = Marshal.PtrToStructure<NativeCredential>(credentialPointer);
            if (nativeCredential.CredentialBlob == IntPtr.Zero
                || nativeCredential.CredentialBlobSize == 0
                || nativeCredential.CredentialBlobSize > MaximumCredentialBytes)
            {
                return false;
            }

            var credentialBytes = new byte[nativeCredential.CredentialBlobSize];
            Marshal.Copy(nativeCredential.CredentialBlob, credentialBytes, 0, credentialBytes.Length);
            try
            {
                secret = new UTF8Encoding(encoderShouldEmitUTF8Identifier: false, throwOnInvalidBytes: true)
                    .GetString(credentialBytes);
                diagnostic = "Credential read from Windows Credential Manager.";
                return true;
            }
            finally
            {
                CryptographicOperations.ZeroMemory(credentialBytes);
            }
        }
        catch (Exception ex) when (IsCredentialFailure(ex))
        {
            secret = null;
            return false;
        }
        finally
        {
            if (credentialPointer != IntPtr.Zero)
            {
                CredFree(credentialPointer);
            }
        }
    }

    /// <summary>
    /// Removes a credential from the current user's Windows Credential Manager.
    /// </summary>
    public bool TryDelete(string target, out string diagnostic)
    {
        diagnostic = "Credential was not deleted.";
        if (!OperatingSystem.IsWindows() || !TryValidateTarget(target))
        {
            return false;
        }

        try
        {
            if (!CredDelete(target, GenericCredentialType, 0))
            {
                return false;
            }

            diagnostic = "Credential deleted from Windows Credential Manager.";
            return true;
        }
        catch (Exception ex) when (IsCredentialFailure(ex))
        {
            return false;
        }
    }

    private static bool TryValidateInput(
        string target,
        string secret,
        CredentialPersistenceMode persistence,
        out byte[] credentialBytes)
    {
        credentialBytes = [];
        if (!TryValidateTarget(target)
            || string.IsNullOrEmpty(secret)
            || persistence is not (CredentialPersistenceMode.SessionOnly or CredentialPersistenceMode.Persistent))
        {
            return false;
        }

        try
        {
            credentialBytes = new UTF8Encoding(encoderShouldEmitUTF8Identifier: false, throwOnInvalidBytes: true)
                .GetBytes(secret);
            return credentialBytes.Length is > 0 and <= MaximumCredentialBytes;
        }
        catch (EncoderFallbackException)
        {
            credentialBytes = [];
            return false;
        }
    }

    private static bool TryValidateTarget(string target) =>
        !string.IsNullOrWhiteSpace(target)
        && target.Length <= 256
        && target.IndexOfAny(['\r', '\n', '\0']) < 0
        && !LooksSecretLike(target);

    private static bool LooksSecretLike(string value)
    {
        var normalized = value.ToLowerInvariant();
        return normalized.Contains("password")
            || normalized.Contains("api-key")
            || normalized.Contains("api_key")
            || normalized.Contains("token")
            || normalized.Contains("secret")
            || normalized.Contains("bearer");
    }

    private static bool IsCredentialFailure(Exception exception) =>
        exception is AccessViolationException
            or DllNotFoundException
            or EntryPointNotFoundException
            or MarshalDirectiveException
            or SEHException
            or SecurityException
            or UnauthorizedAccessException
            or InvalidOperationException
            or ArgumentException;

    private static void ZeroAndFree(IntPtr pointer, int length)
    {
        try
        {
            var zeroes = new byte[length];
            Marshal.Copy(zeroes, 0, pointer, length);
        }
        finally
        {
            Marshal.FreeCoTaskMem(pointer);
        }
    }

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CredWrite(ref NativeCredential userCredential, uint flags);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CredRead(
        string targetName,
        uint type,
        uint reservedFlag,
        out IntPtr credential);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CredDelete(string targetName, uint type, uint flags);

    [DllImport("advapi32.dll")]
    private static extern void CredFree(IntPtr credential);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct NativeCredential
    {
        public uint Flags;
        public uint Type;
        public IntPtr TargetName;
        public IntPtr Comment;
        public System.Runtime.InteropServices.ComTypes.FILETIME LastWritten;
        public uint CredentialBlobSize;
        public IntPtr CredentialBlob;
        public uint Persist;
        public uint AttributeCount;
        public IntPtr Attributes;
        public IntPtr TargetAlias;
        public IntPtr UserName;
    }
}
