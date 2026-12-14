// Compile with the librime headers and library matching your Rime installation.
#include <stdio.h>
#include <stdlib.h>
#include "rime_api.h"

int main(int argc, char **argv) {
  if (argc < 4) return 2;
  RIME_STRUCT(RimeTraits, traits);
  traits.shared_data_dir = argv[1];
  traits.user_data_dir = argv[2];
  traits.log_dir = argv[2];
  traits.app_name = "rime.language_test";
  const char *modules[] = {"default", "levers", "lua", NULL};
  traits.modules = modules;
  RimeApi *api = rime_get_api();
  api->setup(&traits);
  api->initialize(&traits);
  if (!getenv("SNO_PREBUILT") && api->start_maintenance(False)) api->join_maintenance_thread();
  RimeSessionId s = api->create_session();
  if (!api->select_schema(s, "sno_jpn_wubi86_eng")) return 3;
  for (int n = 3; n < argc; n++) {
    api->clear_composition(s);
    api->simulate_key_sequence(s, argv[n]);
    RIME_STRUCT(RimeContext, ctx);
    if (api->get_context(s, &ctx)) {
      printf("%s", argv[n]);
      for (int i = 0; i < ctx.menu.num_candidates && i < 5; ++i) {
        RimeCandidate c = ctx.menu.candidates[i];
        printf("\t%s|%s", c.text, c.comment ? c.comment : "");
      }
      api->free_context(&ctx);
    }
    RIME_STRUCT(RimeCommit, commit);
    if (api->get_commit(s, &commit)) {
      printf("\tcommit=%s", commit.text);
      api->free_commit(&commit);
    }
    puts("");
  }
  api->destroy_session(s);
  api->finalize();
  return 0;
}
