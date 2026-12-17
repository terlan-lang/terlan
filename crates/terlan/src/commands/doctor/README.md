# Project diagnostics

Run `terlc doctor [project-directory]` to validate a project manifest with the build parser.
The command defaults to the current directory and leaves project files untouched.
A directory without a manifest is valid for standalone sources.

The command exits with 0 for a valid project, 1 for a manifest finding,
and 2 for invalid arguments or an inaccessible project directory.
