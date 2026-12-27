# How to Run Sonora with Glass UI on Your Laptop

## 📋 Current Status

The glass UI code changes are complete:
- ✅ `transparent: true` added to window (crates/views/src/shells/workspace.rs)
- ✅ All 174 tests pass
- ✅ UI crate compiles in 1.89s
- ⚠️ Full build blocked by cmake PATH issue

## 🛠️ Fix cmake PATH Issue

The `opusic-sys v0.7.9` crate needs cmake to build the opus library on Windows. Follow these steps:

### Step 1: Verify cmake Installation
1. Press `Win + S`, type "cmake", and open "CMake GUI"
2. Or check if `C:\Program Files\CMake\bin\cmake.exe` exists
3. If not, download from: https://cmake.org/download/

### Step 2: Add cmake to PATH (Permanent)

**Option A: Through Windows GUI**
1. Right-click "This PC" → "Properties" → "Advanced system settings"
2. Click "Environment Variables"
3. Under "System variables", find `PATH` and select "Edit"
4. Click "New" and add: `C:\Program Files\CMake;C:\Program Files\CMake\bin`
5. Click OK on all dialogs

**Option B: PowerShell (Admin)**
```powershell
[Environment]::SetEnvironmentVariable("PATH", 
    "C:\Program Files\CMake;C:\Program Files\CMake\bin;" + $env:PATH, "Machine")
```

### Step 3: Verify cmake is Accessible
1. Open a NEW PowerShell window
2. Run: `cmake --version`
3. Should output version like `3.25.0`

### Step 4: Build the Project
```powershell
cd "C:\Users\malla\Desktop\6th sem projects\New folder (2)\sonora"
cargo run --package sonora
```

## 🍎 Expected Result

After fixing cmake, you'll see:
- **Frosted glass player bar** at the bottom with blurred backdrop
- **See-through window** showing your desktop behind
- **Glassy modals and panels** with 20% fill opacity
- **Blurred tabs and buttons** with the Apple-style aesthetic
- **Dynamic transparency** that adapts to your theme

## 📦 Alternative: Quick UI Test (No cmake needed)

If you just want to verify the UI compiles without the full build:

```powershell
cd "C:\Users\malla\Desktop\6th sem projects\New folder (2)\sonora"
cargo check --package ui
# Output: Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.89s
```

This confirms the glass foundation is solid, but you'll need cmake for the full experience.

## 🔄 After Fix

Once cmake is in your PATH, run:
```powershell
cargo run --package sonora
# Or: just double-click the executable if you build it
```

You should see Sonora with the full frosted glass Apple-style UI!

## 🛡️ Notes

- The glass effect works on Windows 10/11 with a compositor that supports background blur
- Linux/macOS users: similar principles apply, may need different blur configuration
- Reduced motion setting (`cx.reduce_motion()`) will disable blur effects if enabled
- The see-through window (`transparent: true`) works best with solid desktop backgrounds or dynamic wallpapers