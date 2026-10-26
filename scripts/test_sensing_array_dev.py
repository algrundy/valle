"""Guard the boundary between isolated verification and the running stack."""
import contextlib
import importlib.util
import io
from pathlib import Path
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('sensing_array_dev', Path(__file__).with_name('sensing-array-dev.py'))
dev = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dev)


class StackBoundaryTests(unittest.TestCase):
    def test_commands_refuse_before_any_external_action_without_explicit_opt_in(self):
        for command in ['images', 'register', 'vapi', 'revert']:
            with self.subTest(command=command), patch.object(dev, 'run') as run, patch.object(dev.os, 'execve') as execute:
                with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as error:
                    dev.main([command])
                self.assertEqual(error.exception.code, 2)
                run.assert_not_called()
                execute.assert_not_called()

    def test_opt_in_dispatches_only_the_selected_command(self):
        with patch.object(dev, 'register') as register, patch.object(dev, 'images') as images:
            dev.main(['register', '--allow-live-stack'])
            register.assert_called_once_with()
            images.assert_not_called()

    def test_automatic_image_only_revert_cannot_run(self):
        with patch.object(dev, 'run') as run, self.assertRaisesRegex(SystemExit, 'database-compatible'):
            dev.main(['revert', '--allow-live-stack'])
        run.assert_not_called()

    def test_candidate_build_directory_is_separate_from_the_service_launch_path(self):
        self.assertNotEqual(dev.BUILD, dev.ROOT / 'target')
        self.assertTrue(dev.BUILD.is_relative_to(dev.STATE))


if __name__ == '__main__':
    unittest.main()
