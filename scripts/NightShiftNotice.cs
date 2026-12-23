// Optional integration with a standalone lighting controller. Call
// NightShiftNotice.TryPublish(night) once after the device acknowledgements.
// If false, use the controller's existing local notification.
using System;
using System.Threading;

internal static class NightShiftNotice
{
    internal static bool TryPublish(bool night)
    {
        try
        {
            string key = night ? @"Local\Lucent.NightShift.AppliedNight"
                               : @"Local\Lucent.NightShift.AppliedDay";
            using (var signal = EventWaitHandle.OpenExisting(key))
                return signal.Set();
        }
        catch (WaitHandleCannotBeOpenedException) { return false; }
        catch (UnauthorizedAccessException) { return false; }
        catch (System.IO.IOException) { return false; }
    }
}
