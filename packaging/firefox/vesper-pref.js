// Vesper: has Firefox read /etc/firefox/removed-files when it starts. That name is on purpose. A Firefox before 150
// looks only in its own folder, where Mozilla puts an empty file with this name. With any other name, it shows an error.
pref("general.config.filename", "removed-files");
pref("general.config.obscure_value", 0);
pref("general.config.sandbox_enabled", false);
// Nothing but that file: this keeps Firefox from getting a second one from an address.
pref("autoadmin.global_config_url", "", locked);
