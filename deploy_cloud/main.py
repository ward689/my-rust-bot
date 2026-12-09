import os
import stat
import sys

def main():
    binary_path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "apex_moderator")
    if not os.path.exists(binary_path):
        print(f"ERROR: {binary_path} not found!", file=sys.stderr)
        sys.exit(1)

    os.makedirs("data", exist_ok=True)
    st = os.stat(binary_path)
    os.chmod(binary_path, st.st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    print("Starting apex_moderator in cloud mode...", flush=True)
    os.execv(binary_path, [binary_path])

if __name__ == "__main__":
    main()
