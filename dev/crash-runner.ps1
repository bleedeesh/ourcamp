# Cargo's runner for Windows tests in CI (ADR-0089): `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER`.
#
# The runner hands its processes an error mode with SEM_NOGPFAULTERRORBOX, and a process with it
# never reaches Windows Error Reporting: a crash leaves no dump. A child inherits the mode, so this
# script clears its own and starts the test binary, passing the arguments and the exit code on.
# No param block: the test harness's `--flags` must not be taken for PowerShell parameters.

Add-Type -Namespace OurCamp -Name ErrorMode -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("kernel32.dll")]
public static extern uint SetErrorMode(uint mode);
'@
[void][OurCamp.ErrorMode]::SetErrorMode(0)

$program = $args[0]
$rest = if ($args.Count -gt 1) { $args[1..($args.Count - 1)] } else { @() }
& $program @rest
exit $LASTEXITCODE
